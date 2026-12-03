---
name: media-production
description: Use when producing audio (text-to-speech) or images with the media engines: plan the assets, generate them into the workspace, and check the files.
tools: [media]
---

# Media production

- Check which engines are available (`list_engines`); text-to-speech and image engines marked `paid` may need the user's approval per use, so batch sensibly.
- **Plan** the assets first: a list of files with their content (script lines, image prompts), naming (`audio/scene1-01-narrator.mp3`, `images/cover.png`) and format.
- **Speech:** split long scripts at sentence or paragraph boundaries (a few hundred words per file); keep one voice per character.
- **Images:** write concrete prompts (subject, composition, style, lighting); generate one, check it, then the rest.
- **Verify** each output file exists and has a plausible size; report every file produced.
