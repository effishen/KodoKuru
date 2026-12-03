---
name: reverse-engineering
description: Use when analysing binaries, firmware, file formats, protocols or unknown samples: work in an isolated environment and back every finding with reproducible evidence.
---

# Reverse engineering

**Safety:** treat samples as hostile. The user puts them in the workspace's inputs (`/inputs`, read-only), so the originals can't be changed. Never execute them outside an isolated VM; if the workspace has none, propose one first (load `environments`, call `propose_environments`; give it no network unless the analysis needs it).

**Method**
1. **Triage:** `file`, hashes (`sha256sum`), size, `strings -n 8`, entropy (`binwalk -E`), headers (`readelf -h`, `objdump -f`). Note architecture, packing and compression.
2. **Unpack/extract** (`binwalk -e`, `unsquashfs`, `7z x`) from `/inputs` into `work/`.
3. **Static analysis:** imports/exports, interesting strings, functions of interest (`r2 -A`, `objdump -d`, Ghidra headless if installed). Follow references from strings to code.
4. **Dynamic analysis** only inside the VM, and only when static analysis is not enough.
5. **Scripts over one-off commands:** save parsers and decoders in `scripts/` so results can be reproduced.

**Findings log** — keep `notes/FINDINGS.md` up to date. Each finding: the claim, the evidence (command, offset, hash, output excerpt), and a confidence level (confirmed / likely / speculative). Keep observations separate from interpretation. Report what would confirm the open questions.
