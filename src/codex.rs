use serde_json::{Value, json};
use std::{env, io, process::Command};

fn request(event: &Value) -> Option<String> {
    if event["hook_event_name"] != "PermissionRequest" || event["tool_name"] != "Bash" {
        return None;
    }
    let cwd = event["cwd"].as_str()?;
    let command = event["tool_input"]["command"].as_str()?;
    for text in [cwd, command] {
        if text.trim().is_empty() || text.len() > 1024 || text.chars().any(|c|
            c.is_control() || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')) {
            return None;
        }
    }
    Some(format!("目录：{cwd}\n命令：{command}"))
}

fn unlocked() -> bool {
    let Ok(session) = env::var("XDG_SESSION_ID") else {
        return false;
    };
    Command::new("loginctl")
        .args(["show-session", &session, "-p", "LockedHint", "-p", "Active"])
        .output()
        .is_ok_and(|output| {
            let info = String::from_utf8_lossy(&output.stdout);
            output.status.success()
                && info.lines().any(|s| s == "Active=yes")
                && info.lines().any(|s| s == "LockedHint=no")
        })
}

fn decision(code: i32) -> Option<Value> {
    // 10 is also used by the topic shortcut. Never map it to approval.
    let action = match code {
        11 => json!({"behavior":"allow"}),
        12 => json!({"behavior":"deny","message":"用户通过 Anima 拒绝了此次授权"}),
        _ => return None,
    };
    Some(json!({"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":action}}))
}

pub fn approve() {
    let Ok(event) = serde_json::from_reader::<_, Value>(io::stdin().lock()) else {
        return;
    };
    let Some(body) = request(&event) else { return };
    if !unlocked() {
        return;
    }
    let reason = event["tool_input"]["description"]
        .as_str()
        .unwrap_or("请核对工作目录和完整命令。");
    let code = crate::notification::approval_card(&body, reason);
    if let Some(response) = decision(code).filter(|_| unlocked()) {
        println!("{response}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_buttons_decide() {
        for code in [0, 2, 4, 10, 13] {
            assert!(decision(code).is_none());
        }
        for (code, behavior) in [(11, "allow"), (12, "deny")] {
            let response = decision(code).unwrap();
            let hook = &response["hookSpecificOutput"];
            assert_eq!(hook["hookEventName"], "PermissionRequest");
            assert_eq!(hook["decision"]["behavior"], behavior);
        }
    }

    #[test]
    fn validate_command() {
        let mut event = json!({"hook_event_name":"PermissionRequest","tool_name":"Bash","cwd":"/tmp","tool_input":{"command":"pwd"}});
        assert_eq!(request(&event).unwrap(), "目录：/tmp\n命令：pwd");
        for command in ["", "pwd\nls", "ls\u{202e}"] {
            event["tool_input"]["command"] = json!(command);
            assert!(request(&event).is_none());
        }
        event["tool_input"]["command"] = json!("pwd");
        event["tool_name"] = json!("apply_patch");
        assert!(request(&event).is_none());
    }
}
