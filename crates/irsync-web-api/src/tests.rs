use super::*;

#[test]
fn the_stage_is_written_in_lowercase() {
    let s = serde_json::to_string(&StateReply { state: Stage::In }).unwrap();
    assert_eq!(s, r#"{"state":"in"}"#);
    let back: StateReply = serde_json::from_str(r#"{"state":"setup"}"#).unwrap();
    assert_eq!(back.state, Stage::Setup);
}

#[test]
fn access_is_written_in_lowercase_and_none_as_null() {
    let a = AccessSet {
        folder: "photos".to_string(),
        device: "laptop".to_string(),
        access: Some(Access::Ro),
    };
    let s = serde_json::to_string(&a).unwrap();
    assert_eq!(s, r#"{"folder":"photos","device":"laptop","access":"ro"}"#);
    let none: AccessSet =
        serde_json::from_str(r#"{"folder":"p","device":"d","access":null}"#).unwrap();
    assert_eq!(none.access, None);
}

#[test]
fn a_password_needs_twelve_characters_counted_as_characters() {
    assert!(password_problem("elevenchars").is_some());
    assert!(password_problem("twelve chars").is_none());
    // Twelve characters, more bytes.
    assert!(password_problem("ääääääääääää").is_none());
    assert!(password_problem(&"x".repeat(1025)).is_some());
}
