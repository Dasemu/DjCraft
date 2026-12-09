//! The interface language as a setting and a command: an unknown language is refused and changes
//! nothing; a known one is used at once and saved; `settings.set` points to the command.

use super::{run, session};
use djcraft_session::{commands as cmds, FileAccess};
use serde_json::json;

#[test]
fn language_set_accepts_offered_languages_and_refuses_others() {
    let mut s = session(FileAccess::Unconfined);
    let list = run(&mut s, "language.list", json!({}));
    let codes: Vec<&str> =
        list["languages"].as_array().into_iter().flatten().filter_map(|l| l["code"].as_str()).collect();
    assert!(codes.contains(&"en"), "English is always offered: {list}");

    let before = s.config.language.clone();
    assert!(cmds::execute(&mut s, "language.set", &json!({"language": "xx-nonsense"})).is_err());
    assert_eq!(s.config.language, before, "a refused language changes nothing");

    let state = run(&mut s, "language.set", json!({"language": "en"}));
    assert_eq!(s.config.language, "en");
    assert_eq!(state["current"], "en");
    run(&mut s, "language.set", json!({"language": "auto"}));
    assert_eq!(s.config.language, "auto");

    let err = cmds::execute(&mut s, "settings.set", &json!({"key": "language", "value": "en"}));
    assert!(err.is_err_and(|e| e.to_string().contains("language.set")));
}
