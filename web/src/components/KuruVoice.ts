// Record one utterance. The browser and API paths are explicit choices.
// Use mono 16 kHz PCM to avoid depending on the server's WebM/MP4 support.
async function wav(blob: Blob) {
  const audio = new AudioContext();
  const source = await audio
    .decodeAudioData(await blob.arrayBuffer())
    .finally(() => audio.close());
  const offline = new OfflineAudioContext(
    1,
    Math.ceil(source.duration * 16000),
    16000,
  );
  const node = offline.createBufferSource();
  node.buffer = source;
  node.connect(offline.destination);
  node.start();
  const pcm = (await offline.startRendering()).getChannelData(0);
  const data = new DataView(new ArrayBuffer(44 + pcm.length * 2));
  const put = (offset: number, text: string) => {
    for (let i = 0; i < text.length; i++)
      data.setUint8(offset + i, text.charCodeAt(i));
  };
  put(0, "RIFF");
  data.setUint32(4, data.byteLength - 8, true);
  put(8, "WAVEfmt ");
  data.setUint32(16, 16, true);
  data.setUint16(20, 1, true);
  data.setUint16(22, 1, true);
  data.setUint32(24, 16000, true);
  data.setUint32(28, 32000, true);
  data.setUint16(32, 2, true);
  data.setUint16(34, 16, true);
  put(36, "data");
  data.setUint32(40, pcm.length * 2, true);
  pcm.forEach((n, i) =>
    data.setInt16(44 + i * 2, Math.min(1, Math.max(-1, n)) * 32767, true),
  );
  return data.buffer;
}

type Recognition = {
  start(): void;
  abort(): void;
  stop(): void;
  lang: string;
  onresult: (e: {
    results: ArrayLike<ArrayLike<{ transcript: string }>>;
  }) => void;
  onerror: () => void;
  onend: () => void;
};
type Recognizer = new () => Recognition;
const browser = window as Window & {
  SpeechRecognition?: Recognizer;
  webkitSpeechRecognition?: Recognizer;
};
export const recognition =
  browser.SpeechRecognition ?? browser.webkitSpeechRecognition;

export function listen(
  engine: string,
  status: (v: string) => void,
  done: (text: string) => void,
  error: (message: string) => void,
) {
  let active = true;
  const abort = new AbortController();
  let stop = () => {};
  let cancel = () => {};
  let timer: number;
  const finish = (text: string, message = "") => {
    if (!active) return;
    active = false;
    clearTimeout(timer);
    status("");
    if (text.trim()) done(text.trim());
    else
      error(
        message || "I couldn’t hear that. Try again or type your question.",
      );
  };
  const fail = () =>
    finish(
      "",
      "Cannot use the microphone. Check HTTPS, browser support and microphone access.",
    );
  status("Starting microphone…");
  if (engine === "@browser") {
    try {
      if (!recognition) throw new Error();
      const input = new recognition();
      input.lang = navigator.language;
      input.onresult = (e) => finish(e.results[0][0].transcript);
      input.onerror = fail;
      input.onend = () => finish("");
      stop = () => input.stop();
      cancel = () => input.abort();
      input.start();
      status("Listening…");
    } catch {
      fail();
    }
  } else {
    const start = async () => {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      const close = () => stream.getTracks().forEach((t) => t.stop());
      cancel = close;
      if (!active) {
        close();
        return;
      }
      const recorder = new MediaRecorder(stream);
      const chunks: Blob[] = [];
      stop = () => {
        if (recorder.state !== "inactive") recorder.stop();
        close();
      };
      cancel = stop;
      recorder.ondataavailable = (e) => chunks.push(e.data);
      recorder.onerror = () => {
        close();
        fail();
      };
      recorder.onstop = async () => {
        close();
        if (!active) return;
        status("Transcribing…");
        try {
          const body = await wav(new Blob(chunks, { type: recorder.mimeType }));
          if (!active) return;
          const response = await fetch("/api/kurucho/transcribe", {
            method: "POST",
            body,
            headers: {
              "Content-Type": "audio/wav",
              "X-KodoKuru": "1",
              "X-KuruCho-STT": engine,
            },
            signal: abort.signal,
          });
          if (!response.ok) throw new Error();
          finish((await response.json()).text);
        } catch {
          finish(
            "",
            "Couldn’t transcribe this clip. Check your speech engine or type your question.",
          );
        }
      };
      recorder.start();
      status("Listening…");
    };
    start().catch(() => {
      cancel();
      fail();
    });
  }
  timer = window.setTimeout(() => {
    if (active) stop();
  }, 60000);
  return {
    stop: () => stop(),
    cancel: () => {
      active = false;
      clearTimeout(timer);
      abort.abort();
      cancel();
    },
  };
}
