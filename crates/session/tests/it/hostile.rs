//! Every command with missing, wrong-typed, out-of-range and absurd parameters: errors, never
//! panics (AGENTS.md rule 29).

use crate::session;
use craft_mcp::roots::Roots;
use djcraft_session::registry::{Args, ParamType};
use djcraft_session::{commands, FileAccess};
use serde_json::{json, Value};

fn bad_values(ty: ParamType) -> Vec<Value> {
    let mut v = vec![
        json!(null),
        json!([]),
        json!({"nested": {"deep": [1, 2, 3]}}),
        json!(f64::MAX),
        json!(-1e308),
        json!(i64::MIN),
        json!(u64::MAX),
        json!("x".repeat(100_000)),
        json!(""),
        json!("\u{0}"),
        json!("../../../../etc/passwd"),
        json!(true),
    ];
    match ty {
        ParamType::Int { min, max } => {
            v.push(json!(min.saturating_sub(1)));
            v.push(json!(max.saturating_add(1)));
            v.push(json!(0.5));
        }
        ParamType::Number { min, max } => {
            v.push(json!(min - 1.0));
            v.push(json!(max + 1.0));
        }
        ParamType::Deck | ParamType::FxTarget => {
            v.extend([json!(0), json!(5), json!(-1), json!("Z"), json!("master!")]);
        }
        _ => {}
    }
    v
}

#[test]
fn every_command_survives_hostile_parameters() {
    let dir = tempfile::tempdir().unwrap();
    let roots = Roots::new(&[dir.path().to_path_buf()], &[dir.path().to_path_buf()]).unwrap();
    let mut s = session(FileAccess::Confined(roots));
    let whole: [Value; 6] =
        [json!(null), json!([1, 2]), json!("deck"), json!(42), json!({"zz": 1}), json!({})];
    for spec in commands::COMMANDS {
        for p in &whole {
            let _ = commands::execute(&mut s, spec.id, p);
        }
        // Each parameter in turn, the others valid-looking defaults.
        for param in spec.params {
            for bad in bad_values(param.ty) {
                let params = json!({ param.name: bad.clone() });
                let out = commands::execute(&mut s, spec.id, &params);
                // A value the parameter's type refuses never reaches the command.
                let lone = [djcraft_session::ParamSpec { required: false, ..*param }];
                let type_ok = Args::check(&lone, &params).is_ok();
                if !type_ok {
                    assert!(
                        matches!(out, Err(djcraft_session::CommandError::BadParams { .. })),
                        "{} let {}={} through: {:?}",
                        spec.id,
                        param.name,
                        bad.to_string().chars().take(40).collect::<String>(),
                        out
                    );
                }
            }
        }
    }
    // Unknown ids are refused too.
    assert!(commands::execute(&mut s, "deck.self_destruct", &json!({})).is_err());
    assert!(commands::execute(&mut s, &"x".repeat(10_000), &json!({})).is_err());
    // The session still works afterwards.
    assert!(commands::execute(&mut s, "session.state", &json!({})).is_ok());
}
