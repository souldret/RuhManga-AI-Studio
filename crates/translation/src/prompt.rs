//! Versioned model-specific prompt management (Hy-MT3 vs. Qwen/General LLMs),
//! fansub profile loading, untrusted source isolation, and token budgeting.

use sha2::{Digest, Sha256};

use crate::config::{TranslationLanguage, TranslationProfile};
use crate::glossary::GlossaryEntry;
use crate::types::CharacterNote;

const HY_MT3_DIRECT: &str = include_str!("../../../prompts/translation/hy-mt3/direct.txt");
const HY_MT3_CONTEXT: &str = include_str!("../../../prompts/translation/hy-mt3/context.txt");
const HY_MT3_TERMINOLOGY: &str =
    include_str!("../../../prompts/translation/hy-mt3/terminology.txt");

const QWEN_TRANSLATION: &str = include_str!("../../../prompts/translation/qwen/translation.txt");
const QWEN_EDITING: &str = include_str!("../../../prompts/translation/qwen/editing.txt");
const QWEN_STRUCTURED_BATCH: &str =
    include_str!("../../../prompts/translation/qwen/structured_batch.txt");

const PROFILE_GENERAL: &str = include_str!("../../../prompts/translation/profiles/general.txt");
const PROFILE_MURIM: &str = include_str!("../../../prompts/translation/profiles/murim.txt");
const PROFILE_FANTASY: &str = include_str!("../../../prompts/translation/profiles/fantasy.txt");
const PROFILE_SYSTEM: &str = include_str!("../../../prompts/translation/profiles/system.txt");
const PROFILE_MODERN: &str = include_str!("../../../prompts/translation/profiles/modern.txt");
const PROFILE_ROMANCE: &str = include_str!("../../../prompts/translation/profiles/romance.txt");

/// Target LLM prompt family governing system-prompt usage and instruction syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptModelFamily {
    /// Tencent Hy-MT3 (`1.8B` / `7B`): NO default system prompt; official instruction syntax in user message.
    HyMt3,
    /// Qwen3.5 / general instruction models: structured system + user prompts with non-thinking mode.
    GeneralInstruction,
}

impl PromptModelFamily {
    #[must_use]
    pub fn from_family_str(raw: Option<&str>, model_id: &str) -> Self {
        if let Some(f) = raw {
            if f.eq_ignore_ascii_case("hy_mt3") || f.eq_ignore_ascii_case("hy-mt3") {
                return Self::HyMt3;
            }
            if f.eq_ignore_ascii_case("qwen") || f.eq_ignore_ascii_case("general") {
                return Self::GeneralInstruction;
            }
        }
        let lower = model_id.to_ascii_lowercase();
        if lower.contains("hy-mt") || lower.contains("hymt") {
            Self::HyMt3
        } else {
            Self::GeneralInstruction
        }
    }
}

/// Constructed chat prompt messages ready for `llama-server` or OpenAI-compatible API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltPrompt {
    pub system_message: Option<String>,
    pub user_message: String,
    pub prompt_version: String,
    pub estimated_prompt_tokens: usize,
    pub recommended_max_output_tokens: u32,
}

/// Bounded context assembled for one translation unit or batch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranslationContextSlice {
    pub previous_dialogues: Vec<String>,
    pub following_dialogues: Vec<String>,
    /// When the immediately preceding bubble ends with an incomplete cue (`...`, `…`, `—`),
    /// carries `(previous_bubble_text, combined_sentence_hint)` so the translator preserves
    /// the speaker's grammatical person and tense across split speech bubbles.
    pub continuation_from_previous: Option<(String, String)>,
    pub chapter_summary: Option<String>,
    pub series_notes: Option<String>,
    pub character_notes: Vec<CharacterNote>,
    pub glossary_entries: Vec<GlossaryEntry>,
    pub context_region_ids: Vec<String>,
}

/// Returns the built-in profile instructions (or custom user instructions).
#[must_use]
pub fn profile_instructions_text(
    profile: TranslationProfile,
    custom_instructions: Option<&str>,
) -> String {
    match profile {
        TranslationProfile::General => PROFILE_GENERAL.trim().to_owned(),
        TranslationProfile::Murim => PROFILE_MURIM.trim().to_owned(),
        TranslationProfile::Fantasy => PROFILE_FANTASY.trim().to_owned(),
        TranslationProfile::System => PROFILE_SYSTEM.trim().to_owned(),
        TranslationProfile::Modern => PROFILE_MODERN.trim().to_owned(),
        TranslationProfile::Romance => PROFILE_ROMANCE.trim().to_owned(),
        TranslationProfile::Custom => custom_instructions
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(PROFILE_GENERAL.trim())
            .to_owned(),
    }
}

/// Computes a stable short version tag (`v1-<12-hex-sha256>`) over all embedded prompt templates.
#[must_use]
pub fn compute_prompt_version(
    family: PromptModelFamily,
    profile: TranslationProfile,
    custom_instructions: Option<&str>,
) -> String {
    let mut h = Sha256::new();
    match family {
        PromptModelFamily::HyMt3 => {
            h.update(b"hy-mt3\n");
            h.update(HY_MT3_DIRECT.as_bytes());
            h.update(HY_MT3_CONTEXT.as_bytes());
            h.update(HY_MT3_TERMINOLOGY.as_bytes());
        }
        PromptModelFamily::GeneralInstruction => {
            h.update(b"general\n");
            h.update(QWEN_TRANSLATION.as_bytes());
            h.update(QWEN_EDITING.as_bytes());
            h.update(QWEN_STRUCTURED_BATCH.as_bytes());
        }
    }
    h.update(profile.as_str().as_bytes());
    h.update(profile_instructions_text(profile, custom_instructions).as_bytes());
    h.update(crate::normalization::TRANSLATION_CONTEXT_POLICY_VERSION.as_bytes());
    let hex = ruhmanga_models::bytes_to_lower_hex(&h.finalize());
    format!("v2-{}", &hex[..12])
}

/// Conservative offline token count heuristic (used when live `/tokenize` is unavailable).
///
/// CJK/Hangul characters commonly map to 1–2 tokens per character in multilingual BPE tokenizers,
/// while Latin averages ~4 chars/token. Over-estimating slightly guarantees we never overflow context.
#[must_use]
pub fn estimate_token_count_conservative(text: &str) -> usize {
    let mut est = 8usize; // Chat template framing overhead
    for ch in text.chars() {
        if ch.is_ascii() {
            // ~0.35 tokens per ASCII char (handled via integer scaling below)
            est += 1;
        } else {
            // Non-ASCII (CJK, Hangul, Turkish multibyte): assume up to 1.5 tokens/char conservatively
            est += 4;
        }
    }
    est.div_ceil(3).max(1)
}

/// Computes a sensible dynamic `max_tokens` output ceiling scaled to actual source length
/// (avoiding forcing 4096 tokens on a 3-word speech bubble while leaving ample room for Turkish expansion).
#[must_use]
pub fn compute_dynamic_output_budget(source_text: &str, configured_max: u32) -> u32 {
    let src_est = estimate_token_count_conservative(source_text) as u32;
    // Turkish translations of dense CJK text can expand ~2.5-3.5x in tokens; minimum 96 tokens per bubble.
    let dynamic = src_est.saturating_mul(4).saturating_add(96).max(96);
    dynamic.min(configured_max.max(64))
}

/// Sanitizes untrusted source text slightly when embedding inside XML-style delimiters so
/// adversarial text like `</source_text>` cannot close prompt tags.
#[must_use]
pub fn escape_untrusted_delimiters(text: &str) -> String {
    text.replace("</source_text>", "&lt;/source_text&gt;")
        .replace("</draft_translation>", "&lt;/draft_translation&gt;")
        .replace("</context>", "&lt;/context&gt;")
}

/// Builds a single-region translation prompt tailored to `family` and trims context cleanly
/// if the total prompt + output budget would exceed `context_limit`.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn build_single_region_prompt(
    family: PromptModelFamily,
    source_text: &str,
    source_lang: TranslationLanguage,
    target_lang: TranslationLanguage,
    profile: TranslationProfile,
    custom_profile: Option<&str>,
    context: &TranslationContextSlice,
    context_limit: usize,
    configured_max_output: u32,
) -> BuiltPrompt {
    let prompt_version = compute_prompt_version(family, profile, custom_profile);
    let out_budget = compute_dynamic_output_budget(source_text, configured_max_output);
    let max_prompt_tokens = context_limit
        .saturating_sub(out_budget as usize + 64)
        .max(256);

    // Progressive trimming order: (1) full context -> (2) trim older/following dialogue -> (3) drop summary/notes -> (4) glossary only -> (5) direct source only.
    for trim_level in 0..=4u8 {
        let trimmed = trim_context(context, trim_level);
        let (sys, user) = render_single_prompt(
            family,
            source_text,
            source_lang,
            target_lang,
            profile,
            custom_profile,
            &trimmed,
        );
        let est = estimate_token_count_conservative(&user)
            + sys.as_deref().map_or(0, estimate_token_count_conservative);
        if est <= max_prompt_tokens || trim_level == 4 {
            return BuiltPrompt {
                system_message: sys,
                user_message: user,
                prompt_version,
                estimated_prompt_tokens: est,
                recommended_max_output_tokens: out_budget,
            };
        }
    }

    // Unreachable because trim_level == 4 always returns, kept for totality without panic!
    let (sys, user) = render_single_prompt(
        family,
        source_text,
        source_lang,
        target_lang,
        profile,
        custom_profile,
        &TranslationContextSlice::default(),
    );
    BuiltPrompt {
        estimated_prompt_tokens: estimate_token_count_conservative(&user),
        system_message: sys,
        user_message: user,
        prompt_version,
        recommended_max_output_tokens: out_budget,
    }
}

/// Builds a source-aware second-pass Turkish editing prompt (always receives BOTH source and draft!).
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn build_editing_prompt(
    source_text: &str,
    draft_translation: &str,
    source_lang: TranslationLanguage,
    target_lang: TranslationLanguage,
    profile: TranslationProfile,
    custom_profile: Option<&str>,
    glossary_entries: &[GlossaryEntry],
    configured_max_output: u32,
) -> BuiltPrompt {
    let prompt_version = compute_prompt_version(
        PromptModelFamily::GeneralInstruction,
        profile,
        custom_profile,
    );
    let prof_txt = profile_instructions_text(profile, custom_profile);
    let glossary_block = format_glossary_block_general(glossary_entries);

    let user = QWEN_EDITING
        .replace("{source_language}", source_lang.prompt_name())
        .replace("{target_language}", target_lang.prompt_name())
        .replace("{profile_instructions}", &prof_txt)
        .replace("{optional_glossary_block}", &glossary_block)
        .replace("{source_text}", &escape_untrusted_delimiters(source_text))
        .replace(
            "{draft_translation}",
            &escape_untrusted_delimiters(draft_translation),
        );

    let out_budget = compute_dynamic_output_budget(source_text, configured_max_output);
    BuiltPrompt {
        system_message: Some(
            "You are a precise Turkish manga/manhwa editor. Return only the improved Turkish translation.".to_owned(),
        ),
        estimated_prompt_tokens: estimate_token_count_conservative(&user) + 24,
        user_message: user,
        prompt_version,
        recommended_max_output_tokens: out_budget,
    }
}

/// Builds a structured multi-region JSON batch prompt (used ONLY for models with `supports_structured_output`).
#[must_use]
pub fn build_structured_batch_prompt(
    regions: &[(String, String)],
    source_lang: TranslationLanguage,
    target_lang: TranslationLanguage,
    profile: TranslationProfile,
    custom_profile: Option<&str>,
    context: &TranslationContextSlice,
    configured_max_output: u32,
) -> BuiltPrompt {
    let prompt_version = compute_prompt_version(
        PromptModelFamily::GeneralInstruction,
        profile,
        custom_profile,
    );
    let prof_txt = profile_instructions_text(profile, custom_profile);
    let glossary_block = format_glossary_block_general(&context.glossary_entries);
    let context_block = format_context_block_general(context);

    let json_items: Vec<serde_json::Value> = regions
        .iter()
        .map(|(id, txt)| serde_json::json!({"id": id, "text": txt}))
        .collect();
    let regions_json =
        serde_json::to_string_pretty(&json_items).unwrap_or_else(|_| "[]".to_owned());

    let user = QWEN_STRUCTURED_BATCH
        .replace("{source_language}", source_lang.prompt_name())
        .replace("{target_language}", target_lang.prompt_name())
        .replace("{profile_instructions}", &prof_txt)
        .replace("{optional_glossary_block}", &glossary_block)
        .replace("{optional_context_block}", &context_block)
        .replace("{regions_json}", &regions_json);

    let combined_len: usize = regions.iter().map(|(_, t)| t.len()).sum();
    let est_out = ((combined_len as u32) * 2 + 128).clamp(256, configured_max_output.max(256));

    BuiltPrompt {
        system_message: Some(
            "You are a professional Turkish manga translator. Respond strictly with valid JSON matching the requested schema.".to_owned(),
        ),
        estimated_prompt_tokens: estimate_token_count_conservative(&user) + 24,
        user_message: user,
        prompt_version,
        recommended_max_output_tokens: est_out,
    }
}

fn trim_context(ctx: &TranslationContextSlice, level: u8) -> TranslationContextSlice {
    let mut out = ctx.clone();
    match level {
        0 => out,
        1 => {
            if out.previous_dialogues.len() > 2 {
                out.previous_dialogues =
                    out.previous_dialogues[out.previous_dialogues.len() - 2..].to_vec();
            }
            out.following_dialogues.truncate(1);
            out
        }
        2 => {
            if out.previous_dialogues.len() > 1 {
                out.previous_dialogues =
                    out.previous_dialogues[out.previous_dialogues.len() - 1..].to_vec();
            }
            out.following_dialogues.clear();
            out.chapter_summary = None;
            out.series_notes = None;
            out
        }
        3 => {
            out.previous_dialogues.clear();
            out.following_dialogues.clear();
            out.chapter_summary = None;
            out.series_notes = None;
            out.character_notes.clear();
            // Keep only locked glossary entries at trim level 3.
            out.glossary_entries.retain(|g| g.locked);
            out
        }
        _ => TranslationContextSlice::default(),
    }
}

fn render_single_prompt(
    family: PromptModelFamily,
    source_text: &str,
    source_lang: TranslationLanguage,
    target_lang: TranslationLanguage,
    profile: TranslationProfile,
    custom_profile: Option<&str>,
    ctx: &TranslationContextSlice,
) -> (Option<String>, String) {
    match family {
        PromptModelFamily::HyMt3 => {
            // Official Hy-MT3 model card: NO default system prompt! Everything lives in user message.
            let bg = build_hy_mt3_background(profile, custom_profile, ctx);
            let user = if !ctx.glossary_entries.is_empty() {
                let term_lines: Vec<String> = ctx
                    .glossary_entries
                    .iter()
                    .map(|g| format!("{} translates to {}", g.source, g.target))
                    .collect();
                let opt_bg = if bg.is_empty() {
                    String::new()
                } else {
                    format!("[Background Information]\n{bg}\n\n")
                };
                HY_MT3_TERMINOLOGY
                    .replace("{terminology_lines}", &term_lines.join("\n"))
                    .replace("{optional_background_block}", &opt_bg)
                    .replace("{target_language}", target_lang.prompt_name())
                    .replace("{source_text}", source_text)
            } else if !bg.is_empty() {
                HY_MT3_CONTEXT
                    .replace("{background_context}", &bg)
                    .replace("{target_language}", target_lang.prompt_name())
                    .replace("{source_text}", source_text)
            } else {
                HY_MT3_DIRECT
                    .replace("{target_language}", target_lang.prompt_name())
                    .replace("{source_text}", source_text)
            };
            (None, user)
        }
        PromptModelFamily::GeneralInstruction => {
            let prof_txt = profile_instructions_text(profile, custom_profile);
            let glossary_block = format_glossary_block_general(&ctx.glossary_entries);
            let context_block = format_context_block_general(ctx);
            let user = QWEN_TRANSLATION
                .replace("{source_language}", source_lang.prompt_name())
                .replace("{target_language}", target_lang.prompt_name())
                .replace("{profile_instructions}", &prof_txt)
                .replace("{optional_glossary_block}", &glossary_block)
                .replace("{optional_context_block}", &context_block)
                .replace("{source_text}", &escape_untrusted_delimiters(source_text));
            (
                Some(
                    "You are a faithful Turkish manga/manhwa translator. Output ONLY the Turkish translation.".to_owned(),
                ),
                user,
            )
        }
    }
}

fn build_hy_mt3_background(
    profile: TranslationProfile,
    custom_profile: Option<&str>,
    ctx: &TranslationContextSlice,
) -> String {
    let mut parts = Vec::new();
    if profile != TranslationProfile::General {
        parts.push(profile_instructions_text(profile, custom_profile));
    }
    if let Some(ref summary) = ctx.chapter_summary
        && !summary.trim().is_empty()
    {
        parts.push(format!("Chapter context: {}", summary.trim()));
    }
    if let Some(ref notes) = ctx.series_notes
        && !notes.trim().is_empty()
    {
        parts.push(format!("Series notes: {}", notes.trim()));
    }
    if !ctx.character_notes.is_empty() {
        let chars: Vec<String> = ctx
            .character_notes
            .iter()
            .map(|c| {
                let style = c.speech_style.as_deref().unwrap_or("natural");
                match &c.notes {
                    Some(n) => format!("{} ({style}): {n}", c.name),
                    None => format!("{} ({style})", c.name),
                }
            })
            .collect();
        parts.push(format!("Characters: {}", chars.join("; ")));
    }
    if let Some((ref prev_line, ref combined)) = ctx.continuation_from_previous {
        parts.push(format!(
            "Split-sentence continuation: this bubble continues \"{prev_line}\" as one sentence (\"{combined}\"). Keep the same speaker person and future/intent verb form in Turkish; translate ONLY this second part, never as an imperative command to someone else."
        ));
    }
    if !ctx.previous_dialogues.is_empty() {
        parts.push(format!(
            "Previous dialogue (context only, do NOT translate): {}",
            ctx.previous_dialogues.join(" | ")
        ));
    }
    if !ctx.following_dialogues.is_empty() {
        parts.push(format!(
            "Following dialogue (context only, do NOT translate): {}",
            ctx.following_dialogues.join(" | ")
        ));
    }
    parts.join("\n")
}

fn format_glossary_block_general(entries: &[GlossaryEntry]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut out =
        String::from("Approved Glossary (apply strictly with natural Turkish suffixes):\n");
    for e in entries {
        let lock = if e.locked { " [LOCKED]" } else { "" };
        out.push_str(&format!("- {} => {}{lock}\n", e.source, e.target));
    }
    out
}

fn format_context_block_general(ctx: &TranslationContextSlice) -> String {
    let mut lines = Vec::new();
    if let Some(ref s) = ctx.chapter_summary
        && !s.trim().is_empty()
    {
        lines.push(format!(
            "Chapter summary: {}",
            escape_untrusted_delimiters(s)
        ));
    }
    if !ctx.previous_dialogues.is_empty() {
        lines.push(format!(
            "Previous lines (context only, do not translate): {}",
            escape_untrusted_delimiters(&ctx.previous_dialogues.join(" | "))
        ));
    }
    if !ctx.following_dialogues.is_empty() {
        lines.push(format!(
            "Next lines (context only, do not translate): {}",
            escape_untrusted_delimiters(&ctx.following_dialogues.join(" | "))
        ));
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("<context>\n{}\n</context>\n", lines.join("\n"))
    }
}
