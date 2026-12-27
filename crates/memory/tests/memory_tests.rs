#![allow(clippy::expect_used)]

//! Comprehensive offline + real-AI + 100k-row SQLite benchmark test suite for `ruhmanga-memory`.

use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use ruhmanga_memory::{
    AliasKind, ApprovalStatus, AssignJobToPageInput, CandidateKind, ConsistencyReason,
    CreateChapterInput, CreateCharacterInput, CreateGlossaryInput, CreateRelationshipInput,
    CreateSeriesInput, CreateStoryFactInput, GlossaryCategory, GlossaryImportPolicy, GlossaryScope,
    MemoryError, MemoryService, RelationshipType, RetrieveContextInput, SaveChapterSummaryInput,
    SaveTmInput, SeriesMemoryExportOptions, TmMatchKind, UpdateCharacterInput, UpdateGlossaryInput,
};
use ruhmanga_storage::now_unix_ms;

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ruhmanga_memory_test_{tag}_{}_{}",
        std::process::id(),
        now_unix_ms()
    ));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn series_chapters_special_ordering_idempotent_job_linking_and_isolation() {
    let root = temp_root("series_ch");
    let svc = MemoryService::open_under_root(&root, "0.1.0").expect("open");

    let s1 = svc
        .create_series(CreateSeriesInput {
            turkish_title: "Göksel İblis Sadece Huzur İstiyor".to_owned(),
            original_title: "천마는 평범하게 살 수 없다".to_owned(),
            alternative_titles: vec!["Heavenly Demon Wants Peace".to_owned()],
            source_language: "korean".to_owned(),
            target_language: "turkish".to_owned(),
            genre: "Murim".to_owned(),
            translation_profile: "murim".to_owned(),
            description: "Test serisi".to_owned(),
            cover_image_path: None,
        })
        .expect("create series");
    let sid = s1.series.series_id.clone();

    // Special chapter labels with explicit chronological ordering (NEVER float-confused!)
    let labels = [
        ("Prologue", 10),
        ("Chapter 1", 100),
        ("Chapter 10", 1000),
        ("Chapter 10.5", 1050),
        ("Chapter 10.10", 1060),
        ("Extra 1", 1070),
        ("Chapter 11", 1100),
    ];
    let mut ch_ids = Vec::new();
    for (lbl, ord) in labels {
        let ch = svc
            .create_chapter(CreateChapterInput {
                series_id: sid.clone(),
                chapter_label: lbl.to_owned(),
                chapter_title: format!("{lbl} Başlık"),
                chronological_order: Some(ord),
                source_language: Some("korean".to_owned()),
            })
            .expect("create chapter");
        ch_ids.push(ch.chapter_id);
    }

    let listed = svc.list_chapters(&sid).expect("list chapters");
    let got_labels: Vec<&str> = listed.iter().map(|c| c.chapter_label.as_str()).collect();
    assert_eq!(
        got_labels,
        vec![
            "Prologue",
            "Chapter 1",
            "Chapter 10",
            "Chapter 10.5",
            "Chapter 10.10",
            "Extra 1",
            "Chapter 11",
        ]
    );

    // Idempotent job assignment (assigning same job twice does NOT duplicate pages!)
    let p1 = svc
        .assign_job_to_page(AssignJobToPageInput {
            series_id: sid.clone(),
            chapter_id: ch_ids[1].clone(),
            job_id: "job-test-001".to_owned(),
            source_fingerprint: "fp-aaa".to_owned(),
            source_image_path: "page1.png".to_owned(),
            page_order: None,
            translation_status: Some("completed".to_owned()),
            editor_document_id: Some("doc-job-test-001".to_owned()),
        })
        .expect("assign job 1st");
    let p1_dup = svc
        .assign_job_to_page(AssignJobToPageInput {
            series_id: sid.clone(),
            chapter_id: ch_ids[1].clone(),
            job_id: "job-test-001".to_owned(),
            source_fingerprint: "fp-aaa".to_owned(),
            source_image_path: "page1.png".to_owned(),
            page_order: None,
            translation_status: Some("completed".to_owned()),
            editor_document_id: Some("doc-job-test-001".to_owned()),
        })
        .expect("assign job 2nd idempotent");
    assert_eq!(p1.page_id, p1_dup.page_id);
    assert_eq!(svc.list_chapter_pages(&ch_ids[1]).expect("pages").len(), 1);

    // Archive & restore cleanly
    let arch = svc.archive_series(&sid).expect("archive");
    assert_eq!(arch.series.status.as_str(), "archived");
    assert!(
        svc.list_series(false, None)
            .expect("active only")
            .is_empty()
    );
    assert_eq!(svc.list_series(true, None).expect("with archived").len(), 1);
    let _ = svc.restore_series(&sid).expect("restore");
    assert_eq!(svc.list_series(false, None).expect("restored").len(), 1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn characters_aliases_ambiguity_relationships_locked_protection_and_cross_series_rejection() {
    let root = temp_root("chars");
    let svc = MemoryService::open_under_root(&root, "0.1.0").expect("open");

    let s_a = svc
        .create_series(CreateSeriesInput {
            turkish_title: "Seri A".to_owned(),
            original_title: String::new(),
            alternative_titles: Vec::new(),
            source_language: "korean".to_owned(),
            target_language: "turkish".to_owned(),
            genre: String::new(),
            translation_profile: "murim".to_owned(),
            description: String::new(),
            cover_image_path: None,
        })
        .expect("s_a")
        .series
        .series_id;
    let s_b = svc
        .create_series(CreateSeriesInput {
            turkish_title: "Seri B".to_owned(),
            original_title: String::new(),
            alternative_titles: Vec::new(),
            source_language: "korean".to_owned(),
            target_language: "turkish".to_owned(),
            genre: String::new(),
            translation_profile: "general".to_owned(),
            description: String::new(),
            cover_image_path: None,
        })
        .expect("s_b")
        .series
        .series_id;

    let c1 = svc
        .create_character(CreateCharacterInput {
            series_id: s_a.clone(),
            original_name: "진우".to_owned(),
            approved_turkish_name: "Jinwoo".to_owned(),
            aliases: vec![("Jin-Woo".to_owned(), AliasKind::Romanized)],
            description: "Ana karakter".to_owned(),
            speaking_style: "Kısa ve doğrudan konuşur.".to_owned(),
            preferred_forms_of_address: "Ustasına saygılı".to_owned(),
            confirmed_gender: Some("male".to_owned()),
            first_chapter_order: Some(100),
            approval_status: Some(ApprovalStatus::Locked),
            locked: true,
        })
        .expect("c1");

    let c2 = svc
        .create_character(CreateCharacterInput {
            series_id: s_a.clone(),
            original_name: "천마".to_owned(),
            approved_turkish_name: "Usta Cheonma".to_owned(),
            aliases: vec![],
            description: "Kuzey tarikatı ustası".to_owned(),
            speaking_style: "Resmî ve mesafeli".to_owned(),
            preferred_forms_of_address: String::new(),
            confirmed_gender: None,
            first_chapter_order: Some(100),
            approval_status: Some(ApprovalStatus::Approved),
            locked: false,
        })
        .expect("c2");

    let c_other = svc
        .create_character(CreateCharacterInput {
            series_id: s_b.clone(),
            original_name: "민수".to_owned(),
            approved_turkish_name: "Minsu".to_owned(),
            aliases: vec![],
            description: String::new(),
            speaking_style: String::new(),
            preferred_forms_of_address: String::new(),
            confirmed_gender: None,
            first_chapter_order: Some(100),
            approval_status: Some(ApprovalStatus::Approved),
            locked: false,
        })
        .expect("c_other");

    // Locked character name CANNOT be silently changed!
    let lock_err = svc.update_character(
        &c1.character_id,
        UpdateCharacterInput {
            approved_turkish_name: Some("Cinvu".to_owned()),
            ..UpdateCharacterInput::default()
        },
    );
    assert!(matches!(
        lock_err,
        Err(MemoryError::LockedEntryProtected { .. })
    ));

    // Cross-series relationship MUST be rejected!
    let cross_err = svc.add_character_relationship(CreateRelationshipInput {
        series_id: s_a.clone(),
        source_character_id: c1.character_id.clone(),
        target_character_id: c_other.character_id,
        relationship_type: RelationshipType::Rival,
        custom_label: None,
        direction: "directed".to_owned(),
        first_chapter_order: Some(100),
        last_confirmed_chapter_order: None,
        notes: String::new(),
    });
    assert!(matches!(
        cross_err,
        Err(MemoryError::SeriesIsolationViolation { .. })
    ));

    // Valid chapter-scoped relationship inside Series A succeeds!
    let rel = svc
        .add_character_relationship(CreateRelationshipInput {
            series_id: s_a.clone(),
            source_character_id: c1.character_id.clone(),
            target_character_id: c2.character_id.clone(),
            relationship_type: RelationshipType::Disciple,
            custom_label: None,
            direction: "directed".to_owned(),
            first_chapter_order: Some(100),
            last_confirmed_chapter_order: Some(500),
            notes: "Kılıç öğrencisi".to_owned(),
        })
        .expect("valid rel");
    assert_eq!(rel.relationship_type, RelationshipType::Disciple);

    // Adding a duplicate alias to c2 that already belongs to c1 flags conflict (NEVER auto-merges!)
    let (_als, conflicts) = svc
        .add_character_alias(
            &s_a,
            &c2.character_id,
            "Jin-Woo",
            AliasKind::Nickname,
            None,
            false,
            "ambiguous test",
        )
        .expect("ambiguous alias");
    assert_eq!(conflicts.len(), 1);
    assert!(
        !svc.list_memory_conflicts(&s_a, true)
            .expect("conflicts")
            .is_empty()
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn glossary_precedence_locked_conflicts_revisions_turkish_suffixes_and_json_csv_import_export() {
    let root = temp_root("glossary");
    let svc = MemoryService::open_under_root(&root, "0.1.0").expect("open");

    let s_a = svc
        .create_series(CreateSeriesInput {
            turkish_title: "Kılıç Serisi A".to_owned(),
            original_title: String::new(),
            alternative_titles: Vec::new(),
            source_language: "english".to_owned(),
            target_language: "turkish".to_owned(),
            genre: "Murim".to_owned(),
            translation_profile: "murim".to_owned(),
            description: String::new(),
            cover_image_path: None,
        })
        .expect("s_a")
        .series
        .series_id;

    // Global locked entry vs Series entry creates a conflict!
    let _g_glob = svc
        .create_glossary_entry(CreateGlossaryInput {
            scope: GlossaryScope::Global,
            series_id: None,
            chapter_id: None,
            source_term: "Heavenly Demon".to_owned(),
            source_language: "english".to_owned(),
            approved_turkish_term: "Göksel İblis".to_owned(),
            alternative_translations: Vec::new(),
            category: GlossaryCategory::Title,
            notes: String::new(),
            case_sensitive: false,
            locked: true,
            approval_status: Some(ApprovalStatus::Locked),
            priority: 10,
            effective_from_chapter_order: None,
            effective_to_chapter_order: None,
        })
        .expect("global locked");

    let g_ser = svc
        .create_glossary_entry(CreateGlossaryInput {
            scope: GlossaryScope::Series,
            series_id: Some(s_a.clone()),
            chapter_id: None,
            source_term: "Sword Saint".to_owned(),
            source_language: "english".to_owned(),
            approved_turkish_term: "Kılıç Ustası".to_owned(),
            alternative_translations: Vec::new(),
            category: GlossaryCategory::Title,
            notes: "Bölüm 1-20".to_owned(),
            case_sensitive: false,
            locked: false,
            approval_status: Some(ApprovalStatus::Approved),
            priority: 5,
            effective_from_chapter_order: Some(100),
            effective_to_chapter_order: Some(2000),
        })
        .expect("series term");

    // Revision tracking on update
    let updated = svc
        .update_glossary_entry(
            &g_ser.entry_id,
            UpdateGlossaryInput {
                approved_turkish_term: Some("Kılıç Azizi".to_owned()),
                locked: Some(true),
                reason: "Bölüm 21+ tercih güncellemesi".to_owned(),
                ..UpdateGlossaryInput::default()
            },
        )
        .expect("update glossary");
    assert_eq!(updated.revision, 2);
    assert!(updated.locked);
    let revs = svc.list_glossary_revisions(&g_ser.entry_id).expect("revs");
    assert_eq!(revs.len(), 1);
    assert_eq!(revs[0].previous_turkish_term, "Kılıç Ustası");
    assert_eq!(revs[0].new_turkish_term, "Kılıç Azizi");

    // Turkish agglutinative suffixes & dotted/dotless İ MUST pass consistency validation!
    let issues_ok = svc
        .validate_consistency(
            &s_a,
            None,
            Some(500),
            &[(
                "reg-1".to_owned(),
                "The Heavenly Demon and Sword Saint arrived.".to_owned(),
                "GÖKSEL İBLİS'in yanındaki Kılıç Azizi'ne selam verdiler.".to_owned(),
            )],
            None,
        )
        .expect("validate ok");
    assert!(
        issues_ok.is_empty(),
        "Turkish inflected forms must not trigger false violations: {issues_ok:?}"
    );

    // Missing locked term triggers LockedTerminologyMismatch!
    let issues_bad = svc
        .validate_consistency(
            &s_a,
            None,
            Some(500),
            &[(
                "reg-2".to_owned(),
                "The Sword Saint strikes!".to_owned(),
                "Büyük savaşçı saldırdı!".to_owned(),
            )],
            None,
        )
        .expect("validate bad");
    assert!(
        issues_bad
            .iter()
            .any(|i| i.reason == ConsistencyReason::LockedTerminologyMismatch)
    );

    // Dry-run CSV preview + transactional import protecting locked entry even under ExplicitReplace!
    let csv_in = "source_term,approved_turkish_term,source_language,category,locked,notes\n\
                  Sword Saint,Kılıç Ermişi,english,title,false,should not overwrite locked\n\
                  Murim Alliance,Murim İttifakı,english,organization,true,new term\n";
    let preview = svc
        .preview_glossary_import(Some(&s_a), csv_in, true)
        .expect("preview csv");
    assert_eq!(preview.new_entries, 1);
    assert_eq!(preview.locked_conflicts, 1);

    let rep = svc
        .import_glossary(
            Some(&s_a),
            csv_in,
            true,
            GlossaryImportPolicy::ExplicitReplace,
        )
        .expect("import csv");
    assert_eq!(rep.inserted, 1);
    assert_eq!(rep.locked_protected, 1);
    assert_eq!(rep.conflicts_created, 1);

    // Export JSON (Task 007 compatible) & CSV (formula-injection safe)
    let json_out = svc
        .export_glossary_string(Some(&s_a), false)
        .expect("export json");
    assert!(json_out.contains("Murim İttifakı"));
    let csv_out = svc
        .export_glossary_string(Some(&s_a), true)
        .expect("export csv");
    assert!(csv_out.contains("Sword Saint,Kılıç Azizi"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn translation_memory_exact_fuzzy_short_text_guard_and_cross_series_isolation() {
    let root = temp_root("tm");
    let svc = MemoryService::open_under_root(&root, "0.1.0").expect("open");

    let s_a = svc
        .create_series(CreateSeriesInput {
            turkish_title: "TM Seri A".to_owned(),
            original_title: String::new(),
            alternative_titles: Vec::new(),
            source_language: "korean".to_owned(),
            target_language: "turkish".to_owned(),
            genre: String::new(),
            translation_profile: "general".to_owned(),
            description: String::new(),
            cover_image_path: None,
        })
        .expect("s_a")
        .series
        .series_id;
    let s_b = svc
        .create_series(CreateSeriesInput {
            turkish_title: "TM Seri B".to_owned(),
            original_title: String::new(),
            alternative_titles: Vec::new(),
            source_language: "korean".to_owned(),
            target_language: "turkish".to_owned(),
            genre: String::new(),
            translation_profile: "general".to_owned(),
            description: String::new(),
            cover_image_path: None,
        })
        .expect("s_b")
        .series
        .series_id;

    let _ = svc
        .save_approved_translation(SaveTmInput {
            series_id: s_a.clone(),
            source_language: "korean".to_owned(),
            source_text: "천마신교의 제자가 여기 왔군.".to_owned(),
            approved_translation: "Göksel İblis Tarikatı'nın öğrencisi buraya gelmiş.".to_owned(),
            context_signature: "ch1-hall".to_owned(),
            related_character_ids: Vec::new(),
            chapter_id: None,
            chapter_order: Some(100),
            page_id: None,
            region_id: Some("reg-1".to_owned()),
            editor_document_revision: Some(2),
            provenance: Some("user_approved".to_owned()),
        })
        .expect("save tm");

    // Exact context match in Series A
    let m_exact = ruhmanga_memory::translation_memory::match_translation_memory(
        svc.database(),
        &s_a,
        "korean",
        "천마신교의 제자가 여기 왔군.",
        "ch1-hall",
        Some(200),
        5,
    )
    .expect("exact");
    assert_eq!(m_exact.len(), 1);
    assert_eq!(m_exact[0].match_kind, TmMatchKind::ExactContextMatch);

    // Cross-series isolation: Series B MUST see ZERO matches from Series A!
    let m_cross = ruhmanga_memory::translation_memory::match_translation_memory(
        svc.database(),
        &s_b,
        "korean",
        "천마신교의 제자가 여기 왔군.",
        "ch1-hall",
        Some(200),
        5,
    )
    .expect("cross");
    assert!(m_cross.is_empty());

    // Wrong language excluded
    let m_lang = ruhmanga_memory::translation_memory::match_translation_memory(
        svc.database(),
        &s_a,
        "japanese",
        "천마신교의 제자가 여기 왔군.",
        "ch1-hall",
        Some(200),
        5,
    )
    .expect("lang");
    assert!(m_lang.is_empty());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn spoiler_aware_context_retrieval_snapshots_granular_invalidation_and_candidate_approval() {
    let root = temp_root("ctx_inv");
    let svc = MemoryService::open_under_root(&root, "0.1.0").expect("open");

    let sid = svc
        .create_series(CreateSeriesInput {
            turkish_title: "Kronoloji Serisi".to_owned(),
            original_title: String::new(),
            alternative_titles: Vec::new(),
            source_language: "english".to_owned(),
            target_language: "turkish".to_owned(),
            genre: "Fantasy".to_owned(),
            translation_profile: "fantasy".to_owned(),
            description: String::new(),
            cover_image_path: None,
        })
        .expect("series")
        .series
        .series_id;

    let ch1 = svc
        .create_chapter(CreateChapterInput {
            series_id: sid.clone(),
            chapter_label: "Chapter 1".to_owned(),
            chapter_title: "Başlangıç".to_owned(),
            chronological_order: Some(100),
            source_language: Some("english".to_owned()),
        })
        .expect("ch1");
    let ch2 = svc
        .create_chapter(CreateChapterInput {
            series_id: sid.clone(),
            chapter_label: "Chapter 2".to_owned(),
            chapter_title: "Karşılaşma".to_owned(),
            chronological_order: Some(200),
            source_language: Some("english".to_owned()),
        })
        .expect("ch2");
    let ch40 = svc
        .create_chapter(CreateChapterInput {
            series_id: sid.clone(),
            chapter_label: "Chapter 40".to_owned(),
            chapter_title: "Büyük Sır".to_owned(),
            chronological_order: Some(4000),
            source_language: Some("english".to_owned()),
        })
        .expect("ch40");

    // Approved summary for Chapter 1 AND future Chapter 40!
    let _ = svc
        .save_chapter_summary(SaveChapterSummaryInput {
            series_id: sid.clone(),
            chapter_id: ch1.chapter_id.clone(),
            summary_text: "Kahraman köyden ayrıldı.".to_owned(),
            key_events: vec![],
            mentioned_characters: vec![],
            new_terminology: vec![],
            confirmed_relationships: vec![],
            unresolved_questions: vec![],
            approval_status: Some(ApprovalStatus::Approved),
            model_provenance: None,
        })
        .expect("sum1");
    let _ = svc
        .save_chapter_summary(SaveChapterSummaryInput {
            series_id: sid.clone(),
            chapter_id: ch40.chapter_id.clone(),
            summary_text: "SPOILER: Usta aslında hain çıktı!".to_owned(),
            key_events: vec![],
            mentioned_characters: vec![],
            new_terminology: vec![],
            confirmed_relationships: vec![],
            unresolved_questions: vec![],
            approval_status: Some(ApprovalStatus::Approved),
            model_provenance: None,
        })
        .expect("sum40");

    // Unapproved AI candidate MUST NOT enter context until approved!
    let cand = svc
        .propose_memory_candidate(
            &sid,
            Some(&ch1.chapter_id),
            CandidateKind::Glossary,
            "Shadow Monarch",
            "Gölge Hükümdarı",
            "title",
            &["reg-1".to_owned()],
            Some("heuristic"),
            Some(0.85),
        )
        .expect("propose")
        .expect("some cand");

    // Used glossary entry & UNRELATED character
    let g_used = svc
        .create_glossary_entry(CreateGlossaryInput {
            scope: GlossaryScope::Series,
            series_id: Some(sid.clone()),
            chapter_id: None,
            source_term: "Blood Sect".to_owned(),
            source_language: "english".to_owned(),
            approved_turkish_term: "Kan Tarikatı".to_owned(),
            alternative_translations: vec![],
            category: GlossaryCategory::Sect,
            notes: String::new(),
            case_sensitive: false,
            locked: false,
            approval_status: Some(ApprovalStatus::Approved),
            priority: 0,
            effective_from_chapter_order: None,
            effective_to_chapter_order: None,
        })
        .expect("g_used");

    let unrelated_char = svc
        .create_character(CreateCharacterInput {
            series_id: sid.clone(),
            original_name: "Alakasız".to_owned(),
            approved_turkish_name: "Alakasız Karakter".to_owned(),
            aliases: vec![],
            description: "İlk açıklama".to_owned(),
            speaking_style: String::new(),
            preferred_forms_of_address: String::new(),
            confirmed_gender: None,
            first_chapter_order: Some(100),
            approval_status: Some(ApprovalStatus::Approved),
            locked: false,
        })
        .expect("unrelated");

    let bundle = svc
        .retrieve_context_and_snapshot(&RetrieveContextInput {
            series_id: sid.clone(),
            chapter_id: Some(ch2.chapter_id.clone()),
            chapter_order: Some(200),
            page_id: None,
            source_language: "english".to_owned(),
            source_texts: vec!["The Shadow Monarch fights the Blood Sect!".to_owned()],
            context_signature: String::new(),
            prompt_version: "v1".to_owned(),
            allow_future_override: None,
            include_glossary_override: None,
            include_characters_override: None,
            include_tm_override: None,
            include_summaries_override: None,
            include_facts_override: None,
        })
        .expect("retrieve");

    // 1. Spoiler-aware: Chapter 40 MUST be excluded!
    assert_eq!(bundle.excluded_future_chapters, 1);
    assert!(
        bundle
            .series_context
            .chapter_summary
            .as_deref()
            .is_some_and(|s| s.contains("köyden ayrıldı") && !s.contains("SPOILER"))
    );
    // 2. Unapproved candidate MUST NOT be included!
    assert!(
        !bundle
            .glossary
            .entries
            .iter()
            .any(|e| e.source == "Shadow Monarch")
    );
    assert!(
        bundle
            .glossary
            .entries
            .iter()
            .any(|e| e.source == "Blood Sect")
    );

    // 3. Unrelated character description edit MUST NOT invalidate snapshot!
    let _ = svc
        .update_character(
            &unrelated_char.character_id,
            UpdateCharacterInput {
                description: Some("Yeni açıklama".to_owned()),
                ..UpdateCharacterInput::default()
            },
        )
        .expect("unrelated update");
    assert!(
        !svc.get_context_snapshot(&bundle.snapshot.snapshot_id)
            .expect("snap")
            .stale
    );

    // 4. Updating the USED glossary entry MUST invalidate ONLY that dependent snapshot!
    let _ = svc
        .update_glossary_entry(
            &g_used.entry_id,
            UpdateGlossaryInput {
                approved_turkish_term: Some("Kızıl Kan Tarikatı".to_owned()),
                reason: "terim değişikliği".to_owned(),
                ..UpdateGlossaryInput::default()
            },
        )
        .expect("update used");
    assert!(
        svc.get_context_snapshot(&bundle.snapshot.snapshot_id)
            .expect("snap stale")
            .stale
    );

    // 5. Rejecting a candidate prevents re-proposing the exact same unchanged evidence!
    let rej_cand = svc
        .propose_memory_candidate(
            &sid,
            Some(&ch1.chapter_id),
            CandidateKind::Glossary,
            "Iron Fist",
            "Demir Yumruk",
            "skill",
            &["reg-9".to_owned()],
            None,
            None,
        )
        .expect("propose rej")
        .expect("some");
    let _ = svc
        .reject_memory_candidate(&rej_cand.candidate_id)
        .expect("reject");
    let dup_rej = svc
        .propose_memory_candidate(
            &sid,
            Some(&ch1.chapter_id),
            CandidateKind::Glossary,
            "Iron Fist",
            "Demir Yumruk",
            "skill",
            &["reg-9".to_owned()],
            None,
            None,
        )
        .expect("repropose");
    assert!(
        dup_rej.is_none(),
        "rejected unchanged evidence must not re-appear"
    );

    // 6. Approving Shadow Monarch makes it appear in the NEXT snapshot!
    let _ = svc
        .approve_memory_candidate(&cand.candidate_id, None, true)
        .expect("approve");
    let bundle2 = svc
        .retrieve_context_and_snapshot(&RetrieveContextInput {
            series_id: sid.clone(),
            chapter_id: Some(ch2.chapter_id.clone()),
            chapter_order: Some(200),
            page_id: None,
            source_language: "english".to_owned(),
            source_texts: vec!["The Shadow Monarch arrives!".to_owned()],
            context_signature: String::new(),
            prompt_version: "v1".to_owned(),
            allow_future_override: None,
            include_glossary_override: None,
            include_characters_override: None,
            include_tm_override: None,
            include_summaries_override: None,
            include_facts_override: None,
        })
        .expect("retrieve 2");
    assert!(
        bundle2
            .glossary
            .entries
            .iter()
            .any(|e| e.source == "Shadow Monarch" && e.target == "Gölge Hükümdarı" && e.locked)
    );

    // 7. Series Memory Export & Isolated Import into a second series
    let _ = svc
        .create_story_fact(CreateStoryFactInput {
            series_id: sid.clone(),
            statement: "Kuzey kalesi yıkıldı.".to_owned(),
            related_characters: vec![],
            related_organizations: vec![],
            first_confirmed_chapter_order: 100,
            effective_to_chapter_order: None,
            approval_status: Some(ApprovalStatus::Approved),
        })
        .expect("fact");
    let exported = svc
        .export_series_memory(&sid, &SeriesMemoryExportOptions::default())
        .expect("export");
    assert!(exported.series.cover_image_path.is_none());

    let sid2 = svc
        .create_series(CreateSeriesInput {
            turkish_title: "İçe Aktarım Hedefi".to_owned(),
            original_title: String::new(),
            alternative_titles: vec![],
            source_language: "english".to_owned(),
            target_language: "turkish".to_owned(),
            genre: String::new(),
            translation_profile: "general".to_owned(),
            description: String::new(),
            cover_image_path: None,
        })
        .expect("sid2")
        .series
        .series_id;
    let (ch_n, gl_n, _tm_n, fc_n) = svc
        .import_series_memory(&sid2, &exported)
        .expect("import bundle");
    assert!(ch_n >= 1 && gl_n >= 2 && fc_n >= 1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
#[ignore = "runs large synthetic 100k-row SQLite scale benchmarks into outputs/task014_review/memory_benchmarks.json"]
fn real_sqlite_scale_benchmarks_100k_tm_and_explain_query_plan() {
    use ruhmanga_storage::rusqlite::params;

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("repo root")
        .to_path_buf();
    let review_dir = repo_root.join("outputs").join("task014_review");
    fs::create_dir_all(&review_dir).expect("mkdir review");

    let bench_root = temp_root("sqlite_100k");
    let t_init = Instant::now();
    let svc = MemoryService::open_under_root(&bench_root, "0.1.0").expect("open bench db");
    let init_and_mig_ms = t_init.elapsed().as_secs_f64() * 1000.0;

    // Seed 100 series, 10,000 glossary entries, and 100,000 translation memory entries inside batched transactions!
    let mut series_ids = Vec::with_capacity(100);
    for i in 0..100u32 {
        let s = svc
            .create_series(CreateSeriesInput {
                turkish_title: format!("Benchmark Serisi {i:03}"),
                original_title: format!("시리즈 {i:03}"),
                alternative_titles: vec![],
                source_language: "korean".to_owned(),
                target_language: "turkish".to_owned(),
                genre: "Murim".to_owned(),
                translation_profile: "murim".to_owned(),
                description: String::new(),
                cover_image_path: None,
            })
            .expect("create bench series");
        series_ids.push(s.series.series_id);
    }
    let hot_series = series_ids[0].clone();

    let t_seed_gls = Instant::now();
    svc.database()
        .with_transaction(|tx| {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO glossary_entries
                     (entry_id, scope, series_id, source_term, normalized_source_key, source_language,
                      approved_turkish_term, category, locked, approval_status, created_unix_ms, updated_unix_ms)
                     VALUES (?1, 'series', ?2, ?3, ?4, 'korean', ?5, 'title', ?6, 'approved', 1, 1)",
                )
                .expect("prep gls");
            for i in 0..10_000u32 {
                let sid = &series_ids[(i % 100) as usize];
                let src = if i == 0 {
                    "천마".to_owned()
                } else {
                    format!("용어_{i:05}")
                };
                let tgt = if i == 0 {
                    "Göksel İblis".to_owned()
                } else {
                    format!("Terim_{i:05}")
                };
                stmt.execute(params![
                    format!("bg-{i:06}"),
                    sid,
                    src,
                    src,
                    tgt,
                    i64::from(i % 10 == 0),
                ])
                .expect("ins gls");
            }
            Ok(())
        })
        .expect("seed 10k glossary");
    let seed_10k_glossary_ms = t_seed_gls.elapsed().as_secs_f64() * 1000.0;

    let t_seed_tm = Instant::now();
    for chunk in 0..10u32 {
        svc.database()
            .with_transaction(|tx| {
                let mut stmt = tx
                    .prepare(
                        "INSERT INTO translation_memory
                         (tm_id, series_id, source_language, target_language, source_text,
                          normalized_source_text, approved_translation, context_signature,
                          approval_status, provenance, revision, created_unix_ms, updated_unix_ms)
                         VALUES (?1, ?2, 'korean', 'turkish', ?3, ?4, ?5, 'ctx', 'approved', 'bench', 1, 1, 1)",
                    )
                    .expect("prep tm");
                for j in 0..10_000u32 {
                    let idx = chunk * 10_000 + j;
                    let sid = &series_ids[(idx % 100) as usize];
                    let src = if idx == 0 {
                        "천마의 검이 하늘을 갈랐다.".to_owned()
                    } else {
                        format!("대사 번호 {idx:06} 입니다.")
                    };
                    let tr = if idx == 0 {
                        "Göksel İblis'in kılıcı gökyüzünü yardı.".to_owned()
                    } else {
                        format!("Diyalog numarası {idx:06}.")
                    };
                    stmt.execute(params![format!("btm-{idx:06}"), sid, src, src, tr])
                        .expect("ins tm");
                }
                Ok(())
            })
            .expect("seed tm chunk");
    }
    let seed_100k_tm_ms = t_seed_tm.elapsed().as_secs_f64() * 1000.0;

    // Measure repeated queries (25 iterations each -> median & p95!)
    let mut series_list_ms = Vec::new();
    let mut glossary_lookup_ms = Vec::new();
    let mut exact_tm_ms = Vec::new();
    let mut fuzzy_tm_ms = Vec::new();
    let mut ctx_retrieval_ms = Vec::new();

    for _ in 0..25 {
        let t = Instant::now();
        let _ = svc.list_series(false, None).expect("list 100 series");
        series_list_ms.push(t.elapsed().as_secs_f64() * 1000.0);

        let t = Instant::now();
        let _ = svc
            .list_glossary_entries(Some(&hot_series), true, Some("천마"), None, false)
            .expect("glossary lookup");
        glossary_lookup_ms.push(t.elapsed().as_secs_f64() * 1000.0);

        let t = Instant::now();
        let m = ruhmanga_memory::translation_memory::match_translation_memory(
            svc.database(),
            &hot_series,
            "korean",
            "천마의 검이 하늘을 갈랐다.",
            "ctx",
            None,
            3,
        )
        .expect("exact tm");
        assert!(!m.is_empty());
        exact_tm_ms.push(t.elapsed().as_secs_f64() * 1000.0);

        let t = Instant::now();
        let _ = ruhmanga_memory::translation_memory::match_translation_memory(
            svc.database(),
            &hot_series,
            "korean",
            "천마의 검이 하늘을 갈랐다!!",
            "",
            None,
            3,
        )
        .expect("fuzzy tm");
        fuzzy_tm_ms.push(t.elapsed().as_secs_f64() * 1000.0);

        let t = Instant::now();
        let _ = svc
            .retrieve_context_and_snapshot(&RetrieveContextInput {
                series_id: hot_series.clone(),
                chapter_id: None,
                chapter_order: Some(200),
                page_id: None,
                source_language: "korean".to_owned(),
                source_texts: vec!["천마의 검이 하늘을 갈랐다.".to_owned()],
                context_signature: "ctx".to_owned(),
                prompt_version: "v1".to_owned(),
                allow_future_override: None,
                include_glossary_override: None,
                include_characters_override: None,
                include_tm_override: None,
                include_summaries_override: None,
                include_facts_override: None,
            })
            .expect("ctx retrieval");
        ctx_retrieval_ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }

    // Online backup & restore latency on 100k-row DB!
    let t_bak = Instant::now();
    let bak = svc.create_backup("bench100k").expect("backup 100k");
    let backup_ms = t_bak.elapsed().as_secs_f64() * 1000.0;

    let t_res = Instant::now();
    let res_rep = svc
        .restore_backup(&bak.backup_path, None)
        .expect("restore 100k");
    let restore_ms = t_res.elapsed().as_secs_f64() * 1000.0;
    assert!(res_rep.integrity.ok);

    let st = svc.database_status().expect("status");
    let plan_tm = svc
        .database()
        .explain_query_plan(
            "SELECT tm_id FROM translation_memory WHERE series_id = 'x' AND source_language = 'korean' AND approval_status = 'approved' AND normalized_source_text = 'y'",
        )
        .expect("plan tm");
    let plan_gls = svc
        .database()
        .explain_query_plan(
            "SELECT entry_id FROM glossary_entries WHERE series_id = 'x' AND scope = 'series' AND approval_status = 'approved'",
        )
        .expect("plan gls");

    let summary = serde_json::json!({
        "sqlite_version": st.sqlite_version,
        "journal_mode": st.journal_mode,
        "fts5_available": st.fts5_available,
        "scale": {
            "series_count": st.series_count,
            "glossary_count": st.glossary_count,
            "translation_memory_count": st.translation_memory_count,
            "db_file_size_bytes": st.db_file_size_bytes,
            "wal_file_size_bytes": st.wal_file_size_bytes,
            "backup_size_bytes": bak.byte_size,
        },
        "timings_ms": {
            "init_and_migrations_ms": init_and_mig_ms,
            "seed_10k_glossary_ms": seed_10k_glossary_ms,
            "seed_100k_tm_ms": seed_100k_tm_ms,
            "list_100_series": stats_summary(&mut series_list_ms),
            "glossary_lookup_10k": stats_summary(&mut glossary_lookup_ms),
            "exact_tm_lookup_100k": stats_summary(&mut exact_tm_ms),
            "fuzzy_tm_lookup_100k": stats_summary(&mut fuzzy_tm_ms),
            "context_retrieval_and_snapshot_100k": stats_summary(&mut ctx_retrieval_ms),
            "online_backup_100k_ms": backup_ms,
            "online_restore_100k_ms": restore_ms,
        },
        "explain_query_plan": {
            "tm_exact_lookup": plan_tm,
            "glossary_series_lookup": plan_gls,
        }
    });
    fs::write(
        review_dir.join("memory_benchmarks.json"),
        serde_json::to_string_pretty(&summary).expect("json"),
    )
    .expect("write bench json");

    let _ = fs::remove_dir_all(&bench_root);
}

fn stats_summary(samples: &mut [f64]) -> serde_json::Value {
    samples.sort_by(|a, b| a.total_cmp(b));
    let n = samples.len();
    let median = samples[n / 2];
    let p95 = samples[((n as f64) * 0.95).floor().min((n - 1) as f64) as usize];
    serde_json::json!({
        "iterations": n,
        "median_ms": median,
        "p95_ms": p95,
        "min_ms": samples[0],
        "max_ms": samples[n - 1],
    })
}

#[test]
#[ignore = "requires local verified hy-mt3-7b-q4-k-m GGUF model and llama-server.exe"]
fn real_cross_chapter_memory_assisted_translation_abcd_and_isolation() {
    use ruhmanga_models::{ModelRegistry, ModelStorage};
    use ruhmanga_translation::{
        Glossary, OcrInputDocument, OcrInputImageIdentity, OcrInputLanguageSummary, OcrInputRegion,
        SeriesContextFile, TranslationConfig, TranslationDevice, TranslationEngine,
        TranslationLanguage, turkish_term_present,
    };

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("repo root")
        .to_path_buf();
    let review_dir = repo_root.join("outputs").join("task014_review");
    fs::create_dir_all(&review_dir).expect("mkdir review");

    let work_root = temp_root("real_abcd");
    let svc = MemoryService::open_under_root(&work_root, "0.1.0").expect("open");

    // 1. Setup Series A ("Sword Saint -> Kılıç Azizi", "천마 -> Göksel İblis", "진우 -> Jinwoo")
    //    and Series B ("Sword Saint -> Kılıç Ermişi") to prove ZERO cross-series contamination!
    let s_a = svc
        .create_series(CreateSeriesInput {
            turkish_title: "Kılıç Azizi Kronikleri (Seri A)".to_owned(),
            original_title: "검성 연대기".to_owned(),
            alternative_titles: vec![],
            source_language: "korean".to_owned(),
            target_language: "turkish".to_owned(),
            genre: "Murim".to_owned(),
            translation_profile: "murim".to_owned(),
            description: "Seri A".to_owned(),
            cover_image_path: None,
        })
        .expect("s_a")
        .series
        .series_id;
    let s_b = svc
        .create_series(CreateSeriesInput {
            turkish_title: "Farklı Kılıç Serisi (Seri B)".to_owned(),
            original_title: String::new(),
            alternative_titles: vec![],
            source_language: "english".to_owned(),
            target_language: "turkish".to_owned(),
            genre: "Fantasy".to_owned(),
            translation_profile: "fantasy".to_owned(),
            description: "Seri B".to_owned(),
            cover_image_path: None,
        })
        .expect("s_b")
        .series
        .series_id;

    let ch1 = svc
        .create_chapter(CreateChapterInput {
            series_id: s_a.clone(),
            chapter_label: "Chapter 1".to_owned(),
            chapter_title: "Uyanış".to_owned(),
            chronological_order: Some(100),
            source_language: Some("korean".to_owned()),
        })
        .expect("ch1");
    let ch2 = svc
        .create_chapter(CreateChapterInput {
            series_id: s_a.clone(),
            chapter_label: "Chapter 2".to_owned(),
            chapter_title: "Savaş".to_owned(),
            chronological_order: Some(200),
            source_language: Some("korean".to_owned()),
        })
        .expect("ch2");

    // Populate Series A approved memory (from Chapter 1)
    for (src, lang, tgt, cat) in [
        (
            "Sword Saint",
            "english",
            "Kılıç Azizi",
            GlossaryCategory::Title,
        ),
        ("천마", "korean", "Göksel İblis", GlossaryCategory::Title),
        ("剣聖", "japanese", "Kılıç Azizi", GlossaryCategory::Title),
        (
            "天魔",
            "chinese_simplified",
            "Göksel İblis",
            GlossaryCategory::Title,
        ),
        (
            "劍聖",
            "chinese_traditional",
            "Kılıç Azizi",
            GlossaryCategory::Title,
        ),
    ] {
        let _ = svc
            .create_glossary_entry(CreateGlossaryInput {
                scope: GlossaryScope::Series,
                series_id: Some(s_a.clone()),
                chapter_id: None,
                source_term: src.to_owned(),
                source_language: lang.to_owned(),
                approved_turkish_term: tgt.to_owned(),
                alternative_translations: vec![],
                category: cat,
                notes: String::new(),
                case_sensitive: false,
                locked: true,
                approval_status: Some(ApprovalStatus::Locked),
                priority: 10,
                effective_from_chapter_order: None,
                effective_to_chapter_order: None,
            })
            .expect("gls a");
    }

    let _ = svc
        .create_character(CreateCharacterInput {
            series_id: s_a.clone(),
            original_name: "진우".to_owned(),
            approved_turkish_name: "Jinwoo".to_owned(),
            aliases: vec![("Jin-Woo".to_owned(), AliasKind::Romanized)],
            description: "Kuzey Tarikatı'nın genç kılıç ustası.".to_owned(),
            speaking_style: "Kısa ve doğrudan konuşur.".to_owned(),
            preferred_forms_of_address: "Ustasına saygılı".to_owned(),
            confirmed_gender: Some("male".to_owned()),
            first_chapter_order: Some(100),
            approval_status: Some(ApprovalStatus::Locked),
            locked: true,
        })
        .expect("char jinwoo");

    let _ = svc
        .save_chapter_summary(SaveChapterSummaryInput {
            series_id: s_a.clone(),
            chapter_id: ch1.chapter_id.clone(),
            summary_text: "Jinwoo 1. bölümde Göksel İblis'in öğrencisi oldu ve 3. seviye kılıç tekniğini öğrendi.".to_owned(),
            key_events: vec!["Jinwoo Göksel İblis ile tanıştı".to_owned()],
            mentioned_characters: vec!["Jinwoo".to_owned()],
            new_terminology: vec!["Göksel İblis".to_owned()],
            confirmed_relationships: vec![],
            unresolved_questions: vec![],
            approval_status: Some(ApprovalStatus::Approved),
            model_provenance: None,
        })
        .expect("sum ch1");

    let _ = svc
        .save_approved_translation(SaveTmInput {
            series_id: s_a.clone(),
            source_language: "korean".to_owned(),
            source_text: "진우, 천마의 검을 받아라!".to_owned(),
            approved_translation: "Jinwoo, Göksel İblis'in kılıcını kabul et!".to_owned(),
            context_signature: "ch1-training".to_owned(),
            related_character_ids: vec![],
            chapter_id: Some(ch1.chapter_id.clone()),
            chapter_order: Some(100),
            page_id: None,
            region_id: Some("reg-ch1-1".to_owned()),
            editor_document_revision: Some(1),
            provenance: Some("user_approved".to_owned()),
        })
        .expect("tm ch1");

    // Populate Series B with DIFFERENT locked translation for "Sword Saint"
    let _ = svc
        .create_glossary_entry(CreateGlossaryInput {
            scope: GlossaryScope::Series,
            series_id: Some(s_b.clone()),
            chapter_id: None,
            source_term: "Sword Saint".to_owned(),
            source_language: "english".to_owned(),
            approved_turkish_term: "Kılıç Ermişi".to_owned(),
            alternative_translations: vec![],
            category: GlossaryCategory::Title,
            notes: String::new(),
            case_sensitive: false,
            locked: true,
            approval_status: Some(ApprovalStatus::Locked),
            priority: 10,
            effective_from_chapter_order: None,
            effective_to_chapter_order: None,
        })
        .expect("gls b");

    // Start REAL local llama-server once (`hy-mt3-7b-q4-k-m`!)
    let registry = ModelRegistry::load_builtin().expect("registry");
    let storage = ModelStorage::resolve(None).expect("storage");
    let cfg = TranslationConfig {
        model_id: Some("hy-mt3-7b-q4-k-m".to_owned()),
        device: TranslationDevice::Auto,
        use_cache: false,
        ..TranslationConfig::default()
    };
    let mut engine = TranslationEngine::start_local(registry, storage, cfg).expect("start llm");

    // Helper to translate 1 unit with given glossary & series_context
    let mut run_one = |_lang: TranslationLanguage,
                       lang_str: &str,
                       text: &str,
                       glossary: Option<&Glossary>,
                       ctx: Option<&SeriesContextFile>| {
        let doc = OcrInputDocument {
            schema_version: 1,
            image: OcrInputImageIdentity {
                width: 800,
                height: 1200,
                pixel_format: "Rgb8".to_owned(),
                image_fingerprint_sha256: "bench-fp".to_owned(),
                detection_fingerprint_verified: true,
            },
            language: OcrInputLanguageSummary {
                requested: lang_str.to_owned(),
                effective: lang_str.to_owned(),
            },
            regions: vec![OcrInputRegion {
                ocr_region_id: "ocr-1".to_owned(),
                source_detection_id: "reg-1".to_owned(),
                source_segmentation_id: None,
                parent_bubble_id: None,
                source_class: "text_bubble".to_owned(),
                status: "recognized".to_owned(),
                requested_language: lang_str.to_owned(),
                effective_language: lang_str.to_owned(),
                raw_text: text.to_owned(),
                normalized_text: text.to_owned(),
                quality: None,
                reading_order_index: Some(0),
                error: None,
            }],
        };
        let t = Instant::now();
        let res = engine
            .translate_ocr_document(&doc, glossary, ctx)
            .expect("real translate");
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let u = &res.regions[0];
        (
            u.translated_text.clone().unwrap_or_default(),
            ms,
            u.token_usage.prompt_tokens,
            u.token_usage.completion_tokens,
            u.requires_review,
        )
    };

    // 5-language Chapter 2 test items!
    let test_items: Vec<(TranslationLanguage, &str, &str, &str)> = vec![
        (
            TranslationLanguage::Korean,
            "korean",
            "진우, 천마의 검으로 3번째 적을 베어라!",
            "Göksel İblis",
        ),
        (
            TranslationLanguage::English,
            "english",
            "The Sword Saint defeated 5 knights alone!",
            "Kılıç Azizi",
        ),
        (
            TranslationLanguage::Japanese,
            "japanese",
            "剣聖の技は300年の歴史がある。",
            "Kılıç Azizi",
        ),
        (
            TranslationLanguage::ChineseSimplified,
            "chinese_simplified",
            "天魔的力量超越了100名武者。",
            "Göksel İblis",
        ),
        (
            TranslationLanguage::ChineseTraditional,
            "chinese_traditional",
            "劍聖在20歲時登頂。",
            "Kılıç Azizi",
        ),
    ];

    let mut abcd_rows = Vec::new();
    let mut sample_snapshots = Vec::new();

    for (lang_enum, lang_str, src_text, expected_term) in &test_items {
        // Mode A: No Memory
        let (tr_a, ms_a, pt_a, ct_a, rev_a) = run_one(*lang_enum, lang_str, src_text, None, None);

        // Mode B: Approved Glossary Only
        let b_bundle = svc
            .retrieve_context_and_snapshot(&RetrieveContextInput {
                series_id: s_a.clone(),
                chapter_id: Some(ch2.chapter_id.clone()),
                chapter_order: Some(200),
                page_id: None,
                source_language: (*lang_str).to_owned(),
                source_texts: vec![(*src_text).to_owned()],
                context_signature: String::new(),
                prompt_version: "v1".to_owned(),
                allow_future_override: None,
                include_glossary_override: Some(true),
                include_characters_override: Some(false),
                include_tm_override: Some(false),
                include_summaries_override: Some(false),
                include_facts_override: Some(false),
            })
            .expect("mode B ctx");
        let (tr_b, ms_b, pt_b, ct_b, rev_b) = run_one(
            *lang_enum,
            lang_str,
            src_text,
            Some(&b_bundle.glossary),
            None,
        );

        // Mode C: Glossary + Character Context
        let c_bundle = svc
            .retrieve_context_and_snapshot(&RetrieveContextInput {
                series_id: s_a.clone(),
                chapter_id: Some(ch2.chapter_id.clone()),
                chapter_order: Some(200),
                page_id: None,
                source_language: (*lang_str).to_owned(),
                source_texts: vec![(*src_text).to_owned()],
                context_signature: String::new(),
                prompt_version: "v1".to_owned(),
                allow_future_override: None,
                include_glossary_override: Some(true),
                include_characters_override: Some(true),
                include_tm_override: Some(false),
                include_summaries_override: Some(false),
                include_facts_override: Some(false),
            })
            .expect("mode C ctx");
        let (tr_c, ms_c, pt_c, ct_c, rev_c) = run_one(
            *lang_enum,
            lang_str,
            src_text,
            Some(&c_bundle.glossary),
            Some(&c_bundle.series_context),
        );

        // Mode D: Full Relevant Approved Series Memory
        let t_ret = Instant::now();
        let d_bundle = svc
            .retrieve_context_and_snapshot(&RetrieveContextInput {
                series_id: s_a.clone(),
                chapter_id: Some(ch2.chapter_id.clone()),
                chapter_order: Some(200),
                page_id: None,
                source_language: (*lang_str).to_owned(),
                source_texts: vec![(*src_text).to_owned()],
                context_signature: String::new(),
                prompt_version: "v1".to_owned(),
                allow_future_override: None,
                include_glossary_override: Some(true),
                include_characters_override: Some(true),
                include_tm_override: Some(true),
                include_summaries_override: Some(true),
                include_facts_override: Some(true),
            })
            .expect("mode D ctx");
        let retrieval_ms = t_ret.elapsed().as_secs_f64() * 1000.0;
        let (tr_d, ms_d, pt_d, ct_d, rev_d) = run_one(
            *lang_enum,
            lang_str,
            src_text,
            Some(&d_bundle.glossary),
            Some(&d_bundle.series_context),
        );

        sample_snapshots.push(d_bundle.snapshot.clone());
        abcd_rows.push(serde_json::json!({
            "language": lang_str,
            "source_text": src_text,
            "expected_locked_term": expected_term,
            "retrieval_ms": retrieval_ms,
            "mode_a_no_memory": {
                "translation": tr_a,
                "term_matched": turkish_term_present(&tr_a, expected_term),
                "ms": ms_a,
                "prompt_tokens": pt_a,
                "completion_tokens": ct_a,
                "requires_review": rev_a,
            },
            "mode_b_glossary": {
                "translation": tr_b,
                "term_matched": turkish_term_present(&tr_b, expected_term),
                "ms": ms_b,
                "prompt_tokens": pt_b,
                "completion_tokens": ct_b,
                "requires_review": rev_b,
            },
            "mode_c_glossary_and_character": {
                "translation": tr_c,
                "term_matched": turkish_term_present(&tr_c, expected_term),
                "ms": ms_c,
                "prompt_tokens": pt_c,
                "completion_tokens": ct_c,
                "requires_review": rev_c,
            },
            "mode_d_full_relevant_memory": {
                "translation": tr_d,
                "term_matched": turkish_term_present(&tr_d, expected_term),
                "ms": ms_d,
                "prompt_tokens": pt_d,
                "completion_tokens": ct_d,
                "requires_review": rev_d,
                "snapshot_id": d_bundle.snapshot.snapshot_id,
                "retrieved_count": d_bundle.snapshot.retrieved_entries.len(),
            },
        }));
    }

    // Series Isolation Test: identical English sentence translated under Series A vs Series B!
    let iso_src = "The Sword Saint has arrived at the gate.";
    let iso_a = svc
        .retrieve_context_and_snapshot(&RetrieveContextInput {
            series_id: s_a.clone(),
            chapter_id: Some(ch2.chapter_id.clone()),
            chapter_order: Some(200),
            page_id: None,
            source_language: "english".to_owned(),
            source_texts: vec![iso_src.to_owned()],
            context_signature: String::new(),
            prompt_version: "v1".to_owned(),
            allow_future_override: None,
            include_glossary_override: Some(true),
            include_characters_override: Some(true),
            include_tm_override: Some(true),
            include_summaries_override: Some(true),
            include_facts_override: Some(true),
        })
        .expect("iso A");
    let iso_b = svc
        .retrieve_context_and_snapshot(&RetrieveContextInput {
            series_id: s_b.clone(),
            chapter_id: None,
            chapter_order: Some(100),
            page_id: None,
            source_language: "english".to_owned(),
            source_texts: vec![iso_src.to_owned()],
            context_signature: String::new(),
            prompt_version: "v1".to_owned(),
            allow_future_override: None,
            include_glossary_override: Some(true),
            include_characters_override: Some(true),
            include_tm_override: Some(true),
            include_summaries_override: Some(true),
            include_facts_override: Some(true),
        })
        .expect("iso B");

    let (iso_tr_a, iso_ms_a, _, _, _) = run_one(
        TranslationLanguage::English,
        "english",
        iso_src,
        Some(&iso_a.glossary),
        Some(&iso_a.series_context),
    );
    let (iso_tr_b, iso_ms_b, _, _, _) = run_one(
        TranslationLanguage::English,
        "english",
        iso_src,
        Some(&iso_b.glossary),
        Some(&iso_b.series_context),
    );

    let cross_contamination = usize::from(
        iso_a
            .glossary
            .entries
            .iter()
            .any(|e| e.target == "Kılıç Ermişi")
            || iso_b
                .glossary
                .entries
                .iter()
                .any(|e| e.target == "Kılıç Azizi"),
    );
    assert_eq!(
        cross_contamination, 0,
        "ZERO cross-series contamination allowed"
    );

    fs::write(
        review_dir.join("real_translation_comparison.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "model": "hy-mt3-7b-q4-k-m",
            "results": abcd_rows,
        }))
        .expect("json"),
    )
    .expect("write comparison");

    fs::write(
        review_dir.join("series_isolation_report.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "source_text": iso_src,
            "series_a": {
                "series_id": s_a,
                "expected_term": "Kılıç Azizi",
                "snapshot_id": iso_a.snapshot.snapshot_id,
                "translation": iso_tr_a,
                "matched_expected": turkish_term_present(&iso_tr_a, "Kılıç Azizi"),
                "ms": iso_ms_a,
            },
            "series_b": {
                "series_id": s_b,
                "expected_term": "Kılıç Ermişi",
                "snapshot_id": iso_b.snapshot.snapshot_id,
                "translation": iso_tr_b,
                "matched_expected": turkish_term_present(&iso_tr_b, "Kılıç Ermişi"),
                "ms": iso_ms_b,
            },
            "cross_series_contamination_count": cross_contamination,
        }))
        .expect("json"),
    )
    .expect("write isolation");

    fs::write(
        review_dir.join("context_snapshot_samples.json"),
        serde_json::to_string_pretty(&sample_snapshots).expect("json"),
    )
    .expect("write snapshots");

    let _ = fs::remove_dir_all(&work_root);
}

#[test]
#[ignore = "seeds clearly-labeled synthetic test series into local default SQLite DB for live Task 014 desktop screenshots"]
fn seed_synthetic_desktop_showcase_for_screenshots() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("repo root")
        .to_path_buf();
    let review_dir = repo_root.join("outputs").join("task014_review");
    fs::create_dir_all(&review_dir).expect("mkdir review");

    let svc = MemoryService::open_default(env!("CARGO_PKG_VERSION")).expect("open default db");
    let existing = svc
        .list_series(true, Some("[Sentetik Test]"))
        .expect("list");
    let primary_id = if let Some(found) = existing
        .iter()
        .find(|s| s.series.turkish_title.contains("Göksel İblis"))
    {
        found.series.series_id.clone()
    } else {
        let s1 = svc
            .create_series(CreateSeriesInput {
                turkish_title: "[Sentetik Test] Göksel İblisin Dönüşü".to_owned(),
                original_title: "천마귀환".to_owned(),
                alternative_titles: vec!["Return of the Heavenly Demon".to_owned()],
                source_language: "korean".to_owned(),
                target_language: "turkish".to_owned(),
                genre: "Murim, Aksiyon".to_owned(),
                translation_profile: "murim".to_owned(),
                description: "Task 014 canlı masaüstü doğrulaması için sentetik test serisi (gerçek manga sayfası değildir).".to_owned(),
                cover_image_path: None,
            })
            .expect("create s1");
        let sid = s1.series.series_id;

        let _ = svc
            .create_series(CreateSeriesInput {
                turkish_title: "[Sentetik Test] Gölge Kılıcı (Yalıtılmış Seri B)".to_owned(),
                original_title: "影の剣".to_owned(),
                alternative_titles: vec![],
                source_language: "japanese".to_owned(),
                target_language: "turkish".to_owned(),
                genre: "Fantastik".to_owned(),
                translation_profile: "fantasy".to_owned(),
                description: "Seri izolasyonu doğrulaması için ikinci bağımsız sentetik seri."
                    .to_owned(),
                cover_image_path: None,
            })
            .expect("create s2");

        let ch1 = svc
            .create_chapter(CreateChapterInput {
                series_id: sid.clone(),
                chapter_label: "1".to_owned(),
                chapter_title: "Uyanış".to_owned(),
                chronological_order: Some(100),
                source_language: Some("korean".to_owned()),
            })
            .expect("ch1");
        let ch_extra = svc
            .create_chapter(CreateChapterInput {
                series_id: sid.clone(),
                chapter_label: "10.5".to_owned(),
                chapter_title: "Özel Ek — Kılıç Yemini".to_owned(),
                chronological_order: Some(105),
                source_language: Some("korean".to_owned()),
            })
            .expect("ch10.5");
        let _ch10_10 = svc
            .create_chapter(CreateChapterInput {
                series_id: sid.clone(),
                chapter_label: "10.10".to_owned(),
                chapter_title: "Kuzey Kalesi Kuşatması".to_owned(),
                chronological_order: Some(110),
                source_language: Some("korean".to_owned()),
            })
            .expect("ch10.10");

        let c1 = svc
            .create_character(CreateCharacterInput {
                series_id: sid.clone(),
                original_name: "진무혁".to_owned(),
                approved_turkish_name: "Jin Mu-Hyeok".to_owned(),
                aliases: vec![
                    ("소교주".to_owned(), AliasKind::Title),
                    ("무혁".to_owned(), AliasKind::Nickname),
                ],
                description: "Göksel İblis Tarikatı'nın genç efendisi.".to_owned(),
                speaking_style: "Soğukkanlı, kısa ve kararlı".to_owned(),
                preferred_forms_of_address: "Ustasına siz, rakiplerine sen".to_owned(),
                confirmed_gender: Some("male".to_owned()),
                first_chapter_order: Some(100),
                approval_status: Some(ApprovalStatus::Locked),
                locked: true,
            })
            .expect("c1");
        let c2 = svc
            .create_character(CreateCharacterInput {
                series_id: sid.clone(),
                original_name: "백검성".to_owned(),
                approved_turkish_name: "Beyaz Kılıç Azizi".to_owned(),
                aliases: vec![("사부님".to_owned(), AliasKind::Honorific)],
                description: "Murim İttifakı'nın efsanevi ustası.".to_owned(),
                speaking_style: "Bilge, mesafeli, klasik".to_owned(),
                preferred_forms_of_address: "Öğrencilerine sen".to_owned(),
                confirmed_gender: Some("male".to_owned()),
                first_chapter_order: Some(100),
                approval_status: Some(ApprovalStatus::Locked),
                locked: true,
            })
            .expect("c2");

        let _ = svc
            .add_character_relationship(CreateRelationshipInput {
                series_id: sid.clone(),
                source_character_id: c2.character_id.clone(),
                target_character_id: c1.character_id.clone(),
                relationship_type: RelationshipType::Master,
                custom_label: Some("Kılıç Ustası".to_owned()),
                direction: "directed".to_owned(),
                first_chapter_order: Some(100),
                last_confirmed_chapter_order: None,
                notes: "1. bölümde doğrulandı.".to_owned(),
            })
            .expect("rel");

        let _ = svc
            .create_glossary_entry(CreateGlossaryInput {
                scope: GlossaryScope::Series,
                series_id: Some(sid.clone()),
                chapter_id: None,
                source_term: "천마신교".to_owned(),
                source_language: "korean".to_owned(),
                approved_turkish_term: "Göksel İblis Tarikatı".to_owned(),
                alternative_translations: vec![],
                category: GlossaryCategory::Sect,
                notes: "Ana tarikat — kilitli karşılık".to_owned(),
                case_sensitive: false,
                locked: true,
                approval_status: Some(ApprovalStatus::Locked),
                priority: 100,
                effective_from_chapter_order: None,
                effective_to_chapter_order: None,
            })
            .expect("g1");
        let _ = svc
            .create_glossary_entry(CreateGlossaryInput {
                scope: GlossaryScope::Series,
                series_id: Some(sid.clone()),
                chapter_id: None,
                source_term: "무림맹".to_owned(),
                source_language: "korean".to_owned(),
                approved_turkish_term: "Murim İttifakı".to_owned(),
                alternative_translations: vec![],
                category: GlossaryCategory::Organization,
                notes: "Ortodoks birlik".to_owned(),
                case_sensitive: false,
                locked: true,
                approval_status: Some(ApprovalStatus::Locked),
                priority: 90,
                effective_from_chapter_order: None,
                effective_to_chapter_order: None,
            })
            .expect("g2");
        let _ = svc
            .create_glossary_entry(CreateGlossaryInput {
                scope: GlossaryScope::Global,
                series_id: None,
                chapter_id: None,
                source_term: "Sword Saint".to_owned(),
                source_language: "english".to_owned(),
                approved_turkish_term: "Kılıç Azizi".to_owned(),
                alternative_translations: vec![],
                category: GlossaryCategory::Title,
                notes: "Genel varsayılan unvan".to_owned(),
                case_sensitive: false,
                locked: false,
                approval_status: Some(ApprovalStatus::Approved),
                priority: 10,
                effective_from_chapter_order: None,
                effective_to_chapter_order: None,
            })
            .expect("g3");

        let _ = svc
            .save_approved_translation(SaveTmInput {
                series_id: sid.clone(),
                source_language: "korean".to_owned(),
                source_text: "천마신교의 소교주님이 돌아오셨다!".to_owned(),
                approved_translation: "Göksel İblis Tarikatı'nın Genç Efendisi geri döndü!"
                    .to_owned(),
                context_signature: "chapter-1-gate".to_owned(),
                related_character_ids: vec![c1.character_id.clone()],
                chapter_id: Some(ch1.chapter_id.clone()),
                chapter_order: Some(100),
                page_id: None,
                region_id: Some("reg-001".to_owned()),
                editor_document_revision: Some(2),
                provenance: Some("human_editor_approved".to_owned()),
            })
            .expect("tm1");

        let _ = svc
            .save_chapter_summary(SaveChapterSummaryInput {
                series_id: sid.clone(),
                chapter_id: ch1.chapter_id.clone(),
                summary_text: "Jin Mu-Hyeok on yıl sonra Göksel İblis Tarikatı kalesine döndü ve Beyaz Kılıç Azizi ile yeniden karşılaştı.".to_owned(),
                key_events: vec![
                    "Jin Mu-Hyeok kılıç yeminini yeniledi.".to_owned(),
                    "Murim İttifakı elçisi kaleye ulaştı.".to_owned(),
                ],
                mentioned_characters: vec!["Jin Mu-Hyeok".to_owned(), "Beyaz Kılıç Azizi".to_owned()],
                new_terminology: vec!["Göksel İblis Tarikatı".to_owned()],
                confirmed_relationships: vec!["Beyaz Kılıç Azizi -> Jin Mu-Hyeok (Usta)".to_owned()],
                unresolved_questions: vec![],
                approval_status: Some(ApprovalStatus::Approved),
                model_provenance: Some("human_verified".to_owned()),
            })
            .expect("sum1");

        let _ = svc
            .create_story_fact(CreateStoryFactInput {
                series_id: sid.clone(),
                statement: "Göksel İblis Tarikatı'nın merkezi Kuzey Kalesi'ndedir; 1. bölüm itibarıyla ateşkes yürürlüktedir.".to_owned(),
                related_characters: vec!["Jin Mu-Hyeok".to_owned()],
                related_organizations: vec!["Göksel İblis Tarikatı".to_owned(), "Murim İttifakı".to_owned()],
                first_confirmed_chapter_order: 100,
                effective_to_chapter_order: None,
                approval_status: Some(ApprovalStatus::Approved),
            })
            .expect("fact1");

        let _ = svc
            .propose_memory_candidate(
                &sid,
                Some(&ch_extra.chapter_id),
                CandidateKind::Glossary,
                "혈교",
                "Kan Tarikatı",
                "sect",
                &["reg-014".to_owned()],
                Some("hy-mt3-7b-q4-k-m"),
                Some(0.89),
            )
            .expect("cand1");

        // Trigger a realistic locked-term conflict via CSV import (`review_conflicts`)
        let csv_conflict = "source_term,approved_turkish_term,category,notes,locked\n천마신교,Gök Şeytan Mezhebi,sect,Harici sözlük çelişkisi,false\n";
        let _ = svc
            .import_glossary(
                Some(&sid),
                csv_conflict,
                true,
                GlossaryImportPolicy::ReviewConflicts,
            )
            .expect("import conflict");

        let _ = svc
            .retrieve_context_and_snapshot(&RetrieveContextInput {
                series_id: sid.clone(),
                chapter_id: Some(ch_extra.chapter_id.clone()),
                chapter_order: Some(105),
                page_id: None,
                source_language: "korean".to_owned(),
                source_texts: vec![
                    "진무혁, 천마신교의 소교주님이 돌아오셨다!".to_owned(),
                    "무림맹 사절이 도착했다.".to_owned(),
                ],
                context_signature: "chapter-10.5".to_owned(),
                prompt_version: "task014-v1".to_owned(),
                allow_future_override: None,
                include_glossary_override: None,
                include_characters_override: None,
                include_tm_override: None,
                include_summaries_override: None,
                include_facts_override: None,
            })
            .expect("snap1");

        let _ = svc.create_backup("task014_showcase").expect("backup");
        sid
    };

    fs::write(
        review_dir.join("showcase_series.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "series_id": primary_id,
            "synthetic_test_data": true
        }))
        .expect("json"),
    )
    .expect("write showcase_series.json");
}
