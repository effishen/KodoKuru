import { memo } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import rehypeHighlight from "rehype-highlight";

export const Markdown = memo(function Markdown({ text, allowImages = true }: { text: string; allowImages?: boolean }) {
  return (
    <div className="md">
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        rehypePlugins={[
          [rehypeHighlight, { detect: true, ignoreMissing: true }],
        ]}
        components={{
          // Crew excerpts can contain untrusted image URLs. Never fetch them.
          ...(!allowImages && { img: ({ alt }: { alt?: string }) => <>{alt || "[image]"}</> }),
          a: ({ node: _n, ...p }) => (
            <a {...p} target="_blank" rel="noreferrer" />
          ),
        }}
      >
        {text}
      </ReactMarkdown>
    </div>
  );
});
