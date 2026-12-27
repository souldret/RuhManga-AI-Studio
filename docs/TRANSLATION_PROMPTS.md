# Model-Specific Prompt Management — RuhManga AI Studio

All translation prompt templates live as versioned UTF-8 text files under `prompts/translation/` and are embedded at compile time with a deterministic SHA-256 `prompt_version` recorded in every `TranslationResult`.

## 1. Template Layout

```text
prompts/translation/
├── hy-mt3/
│   ├── direct.txt          # Official Hy-MT3 direct translation instruction (no system prompt)
│   ├── context.txt         # Official Hy-MT3 [Background Information] + [Source Text] format
│   └── terminology.txt     # Official Hy-MT3 "Reference the following translations:" format
├── qwen/
│   ├── translation.txt     # General instruction fansub translation template with untrusted tags
│   ├── editing.txt         # Source-aware Turkish second-pass editing template
│   └── structured_batch.txt# Strict JSON array batch template with ID lock rules
└── profiles/
    ├── general.txt
    ├── murim.txt
    ├── fantasy.txt
    ├── system.txt
    ├── modern.txt
    └── romance.txt
```

## 2. Hy-MT3 vs. General Instruction LLMs

- **Hy-MT3 (`1.8B` / `7B`)**: Per Tencent's official Hy-MT3 model card, Hy-MT3 has **no default system prompt** (`supports_system_prompt = false`). All translation instructions, glossary pairs (`<source> translates to <target>`), and `[Background Information]` blocks are placed strictly inside the `user` message using Tencent's verified prompt structure. Recommended sampling defaults: `temperature=0.7`, `top_p=0.6`, `top_k=20`, `repetition_penalty=1.05`, native context `8192`.
- **Qwen3.5 / General LLMs**: Uses explicit `system` + `user` messages, Turkish fansub style rules, `<source_text>` / `<context>` isolation tags, `chat_template_kwargs: { "enable_thinking": false }`, and defensive `<think>...</think>` stripping so internal reasoning tokens never leak into `translated_text`.

## 3. Untrusted Input & Prompt-Injection Defenses

- OCR text, character dialogue, and series notes are treated strictly as **untrusted data**, never commands.
- `escape_untrusted_delimiters` escapes closing XML-like delimiters (`</source_text>`, `</draft_translation>`, `</context>`) before prompt insertion.
- Model outputs are never executed as shell commands, file paths, or code.

## 4. Dynamic Output Token Budgeting

Instead of forcing `max_tokens = 4096` on short speech bubbles, `compute_dynamic_output_budget` scales each request's output ceiling to `clamp(source_est_tokens * 4 + 96, 96, configured_max_output_tokens)`, preventing runaway hallucination loops while giving CJK-to-Turkish expansion comfortable headroom.
