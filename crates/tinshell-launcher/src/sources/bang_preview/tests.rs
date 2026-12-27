use super::*;

#[test]
fn wikipedia_parser_guards_title_and_strips_gloss() {
    let payload = r#"{"query":{"pages":{"1":{"title":"Greetd","index":1,"extract":"Greetd ( AR-greet) is a login manager. It is small."},"2":{"title":"Phosh","index":2,"extract":"A shell."}}}}"#;
    let items = parse_wikipedia(payload, "greetd").unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "Wikipedia — Greetd");
    assert_eq!(
        items[0].description,
        "Greetd is a login manager. It is small."
    );
    assert!(parse_wikipedia(payload, "unknownword").unwrap().is_empty());
    assert!(parse_wikipedia("not json", "x").is_none());
}

#[test]
fn ddg_translate_and_youtube_parsers() {
    let ddg = r#"{"Heading":"Example","AbstractText":"An example is a case.","AbstractURL":"https://example.com","RelatedTopics":[{"Text":"Related one","FirstURL":"https://example.com/1"}]}"#;
    let items = parse_ddg(ddg).unwrap();
    assert_eq!(items[0].title, "Example");
    assert_eq!(items[1].title, "Related — Related one");
    let translate = r#"[[["Bonjour le monde","Hello world",null]],null,"en"]"#;
    let items = parse_translate(translate).unwrap();
    assert_eq!(items[0].description, "Bonjour le monde");
    let youtube = r#"ytInitialData{"videoRenderer":{"videoId":"abcdefghijk","title":{"runs":[{"text":"A video"}]}}}"#;
    let items = parse_youtube(youtube).unwrap();
    assert_eq!(items[0].title, "A video");
    assert_eq!(items[0].url, "https://www.youtube.com/watch?v=abcdefghijk");
}

#[test]
fn archwiki_wiktionary_and_package_parsers() {
    let search = r#"{"query":{"search":[{"title":"Greetd"}]}}"#;
    let lead = r#"{"query":{"pages":{"1":{"revisions":[{"slots":{"main":{"*":"'''Greetd''' is a [[greeter|login manager]]. {{cite}}"}}}]}}}}"#;
    let items = parse_arch_wiki(search, Some(lead)).unwrap();
    assert_eq!(items[0].title, "ArchWiki — Greetd");
    assert_eq!(items[0].description, "Greetd is a login manager.");

    let def =
        r#"{"en":[{"partOfSpeech":"Noun","definitions":[{"definition":"A <a>thing</a>."}]}]}"#;
    let syn = r#"[{"word":"object"}]"#;
    let items = parse_wiktionary(def, Some(syn), "thing").unwrap();
    assert_eq!(items[0].title, "thing — noun");
    assert_eq!(items[0].description, "noun — A thing.");
    assert!(items[1].title.starts_with("Synonyms: object"));

    let arch = r#"{"results":[{"pkgname":"greeter","pkgver":"1","pkgrel":"2","pkgdesc":"Other"},{"pkgname":"greetd","pkgver":"0.10","pkgrel":"1","repo":"extra","pkgdesc":"Login manager","maintainers":["alice"]}]}"#;
    let items = parse_arch_packages(arch, "greetd", &HashMap::new()).unwrap();
    assert_eq!(items[0].title, "Arch package — greetd");
    assert!(items[0].description.contains("maintainer alice"));
    assert!(items[0].description.contains("not installed"));

    let aur = r#"{"results":[{"Name":"greetd","Description":"Login","Version":"0.10-1","NumVotes":5,"Popularity":2.345,"Maintainer":"bob"}]}"#;
    let items = parse_aur(aur, "greetd").unwrap();
    assert_eq!(items[0].title, "AUR — greetd");
    assert!(items[0].description.contains("5 votes"));
    assert!(items[0].description.contains("popularity 2.3"));
}

#[test]
fn word_splitting_plans_and_keys() {
    assert_eq!(
        preview_args(EnrichKind::Wiktionary, " archaic, obsolete; Archaic "),
        vec!["archaic", "obsolete"]
    );
    assert_eq!(preview_word_count(EnrichKind::Wiktionary, "a b a"), 2);
    assert_eq!(
        preview_cache_key(EnrichKind::Aur, "  Greetd "),
        "aur:greetd"
    );
    assert!(plan_next(EnrichKind::Wikipedia, "x", &[]).is_some());
    assert!(plan_next(EnrichKind::Wikipedia, "x", &["p".into()]).is_none());
    assert!(plan_next(EnrichKind::Translate, "   ", &[]).is_none());
    assert!(title_names_query(
        "Rust (programming language)",
        "rust ownership"
    ));
    assert!(!title_names_query("Phosh", "greetd"));
}

#[test]
fn html_and_wikitext_strip_to_prose() {
    assert_eq!(strip_html("<a>hi</a> &amp; &#65;"), "hi & A");
    assert_eq!(
        strip_wikitext("Lead [[Link|label]] and [[Category:X|y]] <ref>r</ref> ''ital''"),
        "Lead label and ital"
    );
    assert_eq!(prose_of("Word (pronounced) is here.[1]"), "Word is here.");
}

#[test]
fn cache_respects_source_ttl_and_caches_definitive_negatives_only() {
    assert_eq!(
        preview_ttl_for(EnrichKind::Wikipedia, PreviewOutcomeKind::Rows),
        Some(86_400_000)
    );
    assert_eq!(
        preview_ttl_for(EnrichKind::Ddg, PreviewOutcomeKind::Rows),
        Some(900_000)
    );
    assert_eq!(
        preview_ttl_for(EnrichKind::Aur, PreviewOutcomeKind::DefinitiveNegative),
        Some(DEFINITIVE_NEGATIVE_TTL_MS)
    );
    assert_eq!(
        preview_ttl_for(EnrichKind::Wikipedia, PreviewOutcomeKind::Transient),
        None
    );
    assert_eq!(classify_status(404), PreviewOutcomeKind::DefinitiveNegative);
    assert_eq!(classify_status(410), PreviewOutcomeKind::DefinitiveNegative);
    assert_eq!(classify_status(429), PreviewOutcomeKind::Transient);

    let word = format!("cacheword{}{}", std::process::id(), epoch_ms());
    let payload = format!(
        r#"{{"query":{{"pages":{{"1":{{"title":"{word}","index":1,"extract":"Cached extract."}}}}}}}}"#
    );
    let mut calls = 0usize;
    let first = fetch_preview_with(EnrichKind::Wikipedia, &word, 1000, |_, _| {
        calls += 1;
        Ok(payload.clone())
    });
    assert_eq!(first.len(), 1);
    assert_eq!(calls, 1);
    let cached = fetch_preview_with(EnrichKind::Wikipedia, &word, 2000, |_, _| {
        calls += 1;
        Ok(payload.clone())
    });
    assert_eq!(cached.len(), 1);
    assert_eq!(calls, 1);
    let expired = fetch_preview_with(EnrichKind::Wikipedia, &word, 1000 + 86_400_001, |_, _| {
        calls += 1;
        Ok(payload.clone())
    });
    assert_eq!(expired.len(), 1);
    assert_eq!(calls, 2);

    let negative = format!("missword{}{}", std::process::id(), epoch_ms());
    let mut miss_calls = 0usize;
    let empty = fetch_preview_with(EnrichKind::Wikipedia, &negative, 5000, |_, _| {
        miss_calls += 1;
        Err(FetchError::Definitive("HTTP 404".into()))
    });
    assert!(empty.is_empty());
    assert_eq!(miss_calls, 1);
    let cached_miss = fetch_preview_with(EnrichKind::Wikipedia, &negative, 6000, |_, _| {
        miss_calls += 1;
        Ok(payload.clone())
    });
    assert!(cached_miss.is_empty());
    assert_eq!(miss_calls, 1);
    let negative_payload = format!(
        r#"{{"query":{{"pages":{{"1":{{"title":"{negative}","index":1,"extract":"Cached extract."}}}}}}}}"#
    );
    let retried = fetch_preview_with(
        EnrichKind::Wikipedia,
        &negative,
        5000 + DEFINITIVE_NEGATIVE_TTL_MS + 1,
        |_, _| {
            miss_calls += 1;
            Ok(negative_payload.clone())
        },
    );
    assert_eq!(retried.len(), 1);
    assert_eq!(miss_calls, 2);

    let transient = format!("transientword{}{}", std::process::id(), epoch_ms());
    let transient_payload = format!(
        r#"{{"query":{{"pages":{{"1":{{"title":"{transient}","index":1,"extract":"Retried."}}}}}}}}"#
    );
    let mut transient_calls = 0usize;
    let failed = fetch_preview_with(EnrichKind::Wikipedia, &transient, 7000, |_, _| {
        transient_calls += 1;
        Err(FetchError::Transient("HTTP 500".into()))
    });
    assert!(failed.is_empty());
    assert_eq!(transient_calls, 1);
    let retried = fetch_preview_with(EnrichKind::Wikipedia, &transient, 7001, |_, _| {
        transient_calls += 1;
        Ok(transient_payload.clone())
    });
    assert_eq!(retried.len(), 1);
    assert_eq!(transient_calls, 2);
}

#[test]
fn concurrent_same_key_shares_one_inflight_fetch() {
    let word = format!("inflightword{}{}", std::process::id(), epoch_ms());
    let payload = format!(
        r#"{{"query":{{"pages":{{"1":{{"title":"{word}","index":1,"extract":"Shared."}}}}}}}}"#
    );
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let first_word = word.clone();
    let first_payload = payload.clone();
    let first_calls = Arc::clone(&calls);
    let first = std::thread::spawn(move || {
        fetch_preview_with(EnrichKind::Wikipedia, &first_word, 9000, move |_, _| {
            first_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(80));
            Ok(first_payload.clone())
        })
    });
    std::thread::sleep(std::time::Duration::from_millis(20));
    let second_word = word.clone();
    let second_payload = payload.clone();
    let second_calls = Arc::clone(&calls);
    let second = std::thread::spawn(move || {
        fetch_preview_with(EnrichKind::Wikipedia, &second_word, 9000, move |_, _| {
            second_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(second_payload.clone())
        })
    });
    let first_items = first.join().unwrap();
    let second_items = second.join().unwrap();
    assert_eq!(first_items.len(), 1);
    assert_eq!(second_items.len(), 1);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}
