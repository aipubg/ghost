---
name: image-generation
description: Generate images from text prompts: craft effective prompts and iterate on results
allowed-tools: ["Read", "Write", "Bash"]
---

Generate high-quality images from text descriptions.

## Prompt crafting
A strong image prompt has:
- **Subject**: what is the main focus? (a mountain landscape, a circuit board, a portrait)
- **Style**: photorealistic / oil painting / pencil sketch / flat vector / pixel art / cinematic
- **Lighting**: soft natural light / dramatic backlight / neon / golden hour
- **Composition**: close-up / wide shot / bird's eye / rule of thirds
- **Mood / atmosphere**: calm, tense, futuristic, vintage
- **Negative prompt** (what to avoid): blurry, watermark, text, extra limbs

## Iteration process
1. Generate with an initial prompt
2. Evaluate: does the image match the intent?
3. If not: identify what is wrong (composition? style? subject missing?)
4. Refine the prompt targeting that specific issue
5. Repeat up to 3 times before asking the user for guidance

## For technical/diagrammatic images
Prefer SVG or Mermaid diagrams (use diagram-creation skill) over generated images — they are more accurate and editable.

## Delivery
- Provide the final prompt used
- Describe what the image shows (for accessibility)
- Note any known limitations (hands, text in images, fine details)
