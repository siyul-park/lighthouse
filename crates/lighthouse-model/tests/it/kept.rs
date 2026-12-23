use lighthouse_model::{
    Abstained, Diagnostic, Explored, Fingerprint, Position, Severity, Span, kept,
};

fn finding(subject: Option<&str>) -> Diagnostic {
    let at = Position { line: 1, col: 1 };
    let mut found = Diagnostic::new(
        "p/a",
        Severity::Error,
        "m",
        "a.go",
        Span { start: at, end: at },
        Fingerprint::from_raw("f"),
    );
    found.subject = subject.map(str::to_owned);
    found
}

#[test]
fn kept_findings_read_back_with_their_subject() {
    let all = vec![finding(Some("a.go\0key")), finding(None)];

    let text = kept::to_string(&all).unwrap();

    assert_eq!(kept::from_str(&text).unwrap(), all);
}

#[test]
fn a_finding_without_a_subject_is_kept_as_it_is_reported() {
    let plain = finding(None);

    assert_eq!(
        kept::to_string(std::slice::from_ref(&plain)).unwrap(),
        serde_json::to_string(&[&plain]).unwrap()
    );
}

#[test]
fn the_reported_form_of_a_finding_has_no_subject() {
    let json = serde_json::to_string(&finding(Some("s"))).unwrap();

    assert!(!json.contains("subject"), "{json}");
    assert_eq!(
        serde_json::from_str::<Diagnostic>(&json).unwrap(),
        finding(None)
    );
}

#[test]
fn kept_serialize() {
    let mut text = Vec::new();

    kept::serialize(
        &[finding(Some("s"))],
        &mut serde_json::Serializer::new(&mut text),
    )
    .unwrap();

    let text = String::from_utf8(text).unwrap();
    assert!(text.contains(r#""subject":"s""#), "{text}");
}

#[test]
fn kept_deserialize() {
    let all = vec![finding(Some("s")), finding(None)];
    let text = kept::to_string(&all).unwrap();

    let read = kept::deserialize(&mut serde_json::Deserializer::from_str(&text)).unwrap();

    assert_eq!(read, all);
}

fn abstentions() -> [Abstained; 5] {
    [
        Abstained::Undecided,
        Abstained::Unbound,
        Abstained::OverBudget,
        Abstained::Failed("x".to_owned()),
        Abstained::Explored(Explored {
            model: "local/m@1".to_owned(),
            confidence: 0.951,
        }),
    ]
}

#[test]
fn why_a_subject_is_left_to_review_is_kept_as_a_value() {
    let all: Vec<Diagnostic> = abstentions()
        .into_iter()
        .map(|why| {
            let mut found = finding(None);
            found.review = Some(why);
            found
        })
        .collect();

    let text = kept::to_string(&all).unwrap();

    assert!(text.contains(r#""review":"over-budget""#), "{text}");
    assert!(text.contains(r#""review":{"failed":"x"}"#), "{text}");
    assert_eq!(kept::from_str(&text).unwrap(), all);
}

#[test]
fn abstentions_say_why_in_the_words_users_read() {
    let said: Vec<String> = abstentions().iter().map(ToString::to_string).collect();

    assert_eq!(
        said,
        [
            "no model decided",
            "no model is bound",
            "the model budget was spent",
            "a model failed: x",
            "explored: local/m@1 said fail at 0.95",
        ]
    );
}

#[test]
fn a_subject_no_model_could_be_asked_about_is_refused() {
    let refused: Vec<bool> = abstentions().iter().map(Abstained::refused).collect();

    assert_eq!(refused, [false, false, true, true, false]);
}
