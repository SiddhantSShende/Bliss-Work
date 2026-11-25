//! HTML + plain-text mail bodies: the Rust port of `app/templates.py` (Jinja2).
//!
//! The templates are kept as the legacy Jinja source text with `{{ name }}` placeholders, filled by a one-pass
//! substitution (HTML parts escaped exactly like Jinja autoescape / markupsafe: `& < > ' "` become
//! `&amp; &lt; &gt; &#39; &#34;`; text parts verbatim). Control flow (`{% if %}`, `{% for %}`) is composed in
//! Rust at the same whitespace boundaries Jinja produces (no `trim_blocks`/`lstrip_blocks`; Jinja drops ONE
//! trailing newline of a template source).
//!
//! Dead legacy modules `templates_invite.py`, `templates_relay.py`, `templates_user_mail.py`, `templates_env.py`
//! are imported by nothing (only `templates.py` and `templates_billing.py` are used) and are NOT ported.
//!
//! Dates are formatted by the caller (PostgreSQL, see [`crate::ports::TimeOps`]) and passed in as strings.
//!
//! STATUS: written without a compiler; never compiled or executed.

/// markupsafe `escape`.
pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\'' => out.push_str("&#39;"),
            '"' => out.push_str("&#34;"),
            other => out.push(other),
        }
    }
    out
}

/// Replace `{{ name }}` placeholders in ONE pass (substituted values are never re-scanned).
pub fn fill(template: &str, ctx: &[(&str, &str)], html: bool) -> String {
    let mut out = String::with_capacity(template.len() + 256);
    let mut rest = template;
    while let Some(start) = rest.find("{{ ") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 3..];
        let Some(end) = after.find(" }}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        if let Some((_, value)) = ctx.iter().find(|(k, _)| *k == name) {
            if html {
                out.push_str(&escape_html(value));
            } else {
                out.push_str(value);
            }
        }
        rest = &after[end + 3..];
    }
    out.push_str(rest);
    out
}

const FOOTER_HTML: &str = r##"          <tr><td style="padding:16px 40px 28px 40px;border-top:1px solid #eee;">
            <p style="margin:0;font-size:12px;line-height:1.6;color:#9aa0a6;">
              BlissWork &middot; Questions? Contact
              <a href="mailto:{{ support_email }}" style="color:#9aa0a6;">{{ support_email }}</a>
            </p>
          </td></tr>
"##;

const FOOTER_TEXT: &str = "\n--\nBlissWork \u{b7} Questions? Contact {{ support_email }}\n";

const CARD_TAIL: &str = "        </table>\n      </td></tr>\n    </table>\n  </body>\n</html>\n";

fn strip_one_newline(s: &str) -> &str {
    s.strip_suffix('\n').unwrap_or(s)
}

// ---- invite ---------------------------------------------------------------------------------------------------

const INVITE_HEAD: &str = r##"<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>You're invited to {{ org_name }} on BlissWork</title>
  </head>
  <body style="margin:0;padding:0;background:#f4f5f7;font-family:Arial,Helvetica,sans-serif;color:#1a1a1a;">
    <table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="background:#f4f5f7;padding:32px 0;">
      <tr>
        <td align="center">
          <table role="presentation" width="560" cellpadding="0" cellspacing="0"
                 style="background:#ffffff;border-radius:12px;overflow:hidden;box-shadow:0 1px 4px rgba(0,0,0,0.08);">
            <tr>
              <td style="padding:32px 40px 8px 40px;">
                <h1 style="margin:0 0 16px 0;font-size:22px;line-height:1.3;">
                  You're invited to {{ org_name }}
                </h1>
                <p style="margin:0 0 16px 0;font-size:15px;line-height:1.6;color:#444;">
                  {{ invited_by }} has invited you to join
                  <strong>{{ org_name }}</strong> on BlissWork.
                </p>
              </td>
            </tr>
            <tr>
              <td align="center" style="padding:8px 40px 24px 40px;">
                <a href="{{ invite_url }}"
                   style="display:inline-block;background:#4f46e5;color:#ffffff;text-decoration:none;
                          font-size:16px;font-weight:bold;padding:14px 32px;border-radius:8px;">
                  Accept invitation
                </a>
              </td>
            </tr>
            <tr>
              <td style="padding:0 40px 32px 40px;">
                <p style="margin:0 0 8px 0;font-size:13px;line-height:1.6;color:#666;">
                  Or paste this link into your browser:
                </p>
                <p style="margin:0 0 20px 0;font-size:13px;line-height:1.6;word-break:break-all;">
                  <a href="{{ invite_url }}" style="color:#4f46e5;">{{ invite_url }}</a>
                </p>
                <p style="margin:0;font-size:13px;line-height:1.6;color:#999;">
                  This invitation expires on <strong>{{ expires_at }}</strong>.
                </p>
              </td>
            </tr>
"##;
const INVITE_TAIL: &str =
    "          </table>\n        </td>\n      </tr>\n    </table>\n  </body>\n</html>\n";

const INVITE_TEXT: &str = "You're invited to {{ org_name }} on BlissWork\n\n{{ invited_by }} has invited you to join {{ org_name }} on BlissWork.\n\nAccept your invitation:\n{{ invite_url }}\n\nThis invitation expires on {{ expires_at }}.\n";

/// `(text_body, html_body)`.
pub fn render_invite_email(
    org_name: &str,
    invited_by: &str,
    invite_url: &str,
    expires_at: &str,
    support_email: &str,
) -> (String, String) {
    let ctx = [
        ("org_name", org_name),
        ("invited_by", invited_by),
        ("invite_url", invite_url),
        ("expires_at", expires_at),
        ("support_email", support_email),
    ];
    let html_src = format!("{INVITE_HEAD}{FOOTER_HTML}{INVITE_TAIL}");
    let text_src = format!("{INVITE_TEXT}{FOOTER_TEXT}");
    (
        fill(strip_one_newline(&text_src), &ctx, false),
        fill(strip_one_newline(&html_src), &ctx, true),
    )
}

// ---- new message ----------------------------------------------------------------------------------------------

const NEW_MSG_HEAD: &str = r##"<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>New message from {{ sender_username }} on BlissWork</title>
  </head>
  <body style="margin:0;padding:0;background:#f4f5f7;font-family:Arial,Helvetica,sans-serif;color:#1a1a1a;">
    <table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="background:#f4f5f7;padding:32px 0;">
      <tr><td align="center">
        <table role="presentation" width="560" cellpadding="0" cellspacing="0"
               style="background:#ffffff;border-radius:12px;overflow:hidden;box-shadow:0 1px 4px rgba(0,0,0,0.08);">
          <tr><td style="padding:32px 40px 8px 40px;">
            <h1 style="margin:0 0 16px 0;font-size:22px;line-height:1.3;">
              {{ sender_username }} sent you a message
            </h1>
            <blockquote style="margin:0 0 16px 0;padding:12px 16px;border-left:3px solid #4f46e5;
                               background:#f7f7fb;font-size:15px;line-height:1.55;color:#333;">
              {{ body_preview }}
            </blockquote>
          </td></tr>
          <tr><td align="center" style="padding:8px 40px 24px 40px;">
            <a href="{{ link }}"
               style="display:inline-block;background:#4f46e5;color:#ffffff;text-decoration:none;
                      font-size:16px;font-weight:bold;padding:14px 32px;border-radius:8px;">
              Reply in BlissWork
            </a>
          </td></tr>
          <tr><td style="padding:0 40px 32px 40px;">
            <p style="margin:0;font-size:13px;line-height:1.6;color:#999;">
              You're getting this because you weren't online when the message arrived.
              You can change notification settings in BlissWork → Profile.
            </p>
          </td></tr>
"##;

const NEW_MSG_TEXT: &str = "{{ sender_username }} sent you a message on BlissWork.\n\n> {{ body_preview }}\n\nReply: {{ link }}\n\nYou're getting this because you weren't online when the message arrived.\n";

/// `(text_body, html_body)` for the offline-relay "you got a new message" mail.
pub fn render_new_message_email(
    sender_username: &str,
    body_preview: &str,
    link: &str,
    support_email: &str,
) -> (String, String) {
    let ctx = [
        ("sender_username", sender_username),
        ("body_preview", body_preview),
        ("link", link),
        ("support_email", support_email),
    ];
    let html_src = format!("{NEW_MSG_HEAD}{FOOTER_HTML}{CARD_TAIL}");
    let text_src = format!("{NEW_MSG_TEXT}{FOOTER_TEXT}");
    (
        fill(strip_one_newline(&text_src), &ctx, false),
        fill(strip_one_newline(&html_src), &ctx, true),
    )
}

// ---- new task -------------------------------------------------------------------------------------------------

const TASK_A: &str = r##"<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>{{ heading }} on BlissWork</title>
  </head>
  <body style="margin:0;padding:0;background:#f4f5f7;font-family:Arial,Helvetica,sans-serif;color:#1a1a1a;">
    <table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="background:#f4f5f7;padding:32px 0;">
      <tr><td align="center">
        <table role="presentation" width="560" cellpadding="0" cellspacing="0"
               style="background:#ffffff;border-radius:12px;overflow:hidden;box-shadow:0 1px 4px rgba(0,0,0,0.08);">
          <tr><td style="padding:32px 40px 8px 40px;">
            <h1 style="margin:0 0 8px 0;font-size:22px;line-height:1.3;">
              {{ heading }}
            </h1>
            <h2 style="margin:0 0 12px 0;font-size:17px;line-height:1.4;color:#333;">
              {{ title }}
            </h2>
            "##;
// body of `{% if description %}` .. `{% endif %}`
const TASK_IF_DESC: &str = r##"
            <p style="margin:0 0 16px 0;font-size:15px;line-height:1.6;color:#444;white-space:pre-wrap;overflow-wrap:anywhere;">
              {{ description }}
            </p>
            "##;
const TASK_C: &str = "\n            ";
const TASK_IF_ASSIGNED: &str = r##"
            <p style="margin:0 0 16px 0;font-size:13px;line-height:1.6;color:#666;">
              Assigned {{ assigned_at }}
            </p>
            "##;
const TASK_D: &str = r##"
          </td></tr>
          <tr><td align="center" style="padding:8px 40px 24px 40px;">
            <a href="{{ link }}"
               style="display:inline-block;background:#4f46e5;color:#ffffff;text-decoration:none;
                      font-size:16px;font-weight:bold;padding:14px 32px;border-radius:8px;">
              Open in BlissWork
            </a>
          </td></tr>
          <tr><td style="padding:0 40px 32px 40px;">
            <p style="margin:0;font-size:13px;line-height:1.6;color:#999;">
              {{ footer_note }}
            </p>
          </td></tr>
"##;

/// `(text_body, html_body)` for the offline-relay "you got a new task" mail. With `channel_name` the heading and
/// footer say the assignee was reached through that channel's membership.
pub fn render_new_task_email(
    sender_username: &str,
    title: &str,
    description: &str,
    link: &str,
    channel_name: Option<&str>,
    assigned_at: &str,
    support_email: &str,
) -> (String, String) {
    let (heading, footer_note) = match channel_name {
        Some(ch) if !ch.is_empty() => (
            format!("{sender_username} assigned a task to #{ch}"),
            format!(
                "You're getting this because you're a member of #{ch} and weren't online when the task was assigned."
            ),
        ),
        _ => (
            format!("{sender_username} assigned you a task"),
            "You're getting this because you weren't online when the task was assigned.".to_owned(),
        ),
    };
    let ctx = [
        ("heading", heading.as_str()),
        ("title", title),
        ("description", description),
        ("link", link),
        ("footer_note", footer_note.as_str()),
        ("assigned_at", assigned_at),
        ("support_email", support_email),
    ];
    let mut html_src = String::from(TASK_A);
    if !description.is_empty() {
        html_src.push_str(TASK_IF_DESC);
    }
    html_src.push_str(TASK_C);
    if !assigned_at.is_empty() {
        html_src.push_str(TASK_IF_ASSIGNED);
    }
    html_src.push_str(TASK_D);
    html_src.push_str(FOOTER_HTML);
    html_src.push_str(CARD_TAIL);

    let mut text_src = String::from("{{ heading }} on BlissWork.\n\nTitle: {{ title }}\n");
    if !description.is_empty() {
        text_src.push_str("\n{{ description }}\n");
    }
    text_src.push('\n');
    if !assigned_at.is_empty() {
        text_src.push_str("\nAssigned: {{ assigned_at }}\n");
    }
    text_src.push_str("\nOpen in BlissWork: {{ link }}\n\n{{ footer_note }}\n");
    text_src.push_str(FOOTER_TEXT);
    (
        fill(strip_one_newline(&text_src), &ctx, false),
        fill(strip_one_newline(&html_src), &ctx, true),
    )
}

// ---- user-composed mail ---------------------------------------------------------------------------------------

const USER_HEAD: &str = r##"<!doctype html>
<html><body style="margin:0;padding:24px;background:#ffffff;
  font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;
  font-size:15px;line-height:1.6;color:#111827;">
  <div style="white-space:pre-wrap;">{{ body }}</div>
  <hr style="margin:28px 0 12px;border:0;border-top:1px solid #e5e7eb;">"##;

/// `(text_body, html_body)` for a user's own mail relayed to an external address. `body` is the author's plain
/// text and is not interpreted as markup. `skipped_files` names attachments this copy does not carry.
pub fn render_user_mail(
    body: &str,
    sender_name: &str,
    sender_address: &str,
    skipped_files: &[String],
) -> (String, String) {
    let sender_name = if sender_name.is_empty() {
        "a BlissWork user"
    } else {
        sender_name
    };
    let n = skipped_files.len();
    let plural_s = if n == 1 { "" } else { "s" };
    let it_them = if n == 1 { "it" } else { "them" };
    let names = skipped_files.join(", ");
    let count = n.to_string();
    let ctx = [
        ("body", body),
        ("sender_name", sender_name),
        ("sender_address", sender_address),
        ("count", count.as_str()),
        ("plural_s", plural_s),
        ("names", names.as_str()),
        ("it_them", it_them),
    ];

    // HTML. `{%- if skipped_files %}` strips the whitespace before it, `{%- endif %}` the whitespace before it.
    let mut html_src = String::from(USER_HEAD);
    if n > 0 {
        html_src.push_str(
            "\n  <p style=\"margin:0 0 8px;font-size:12px;color:#6b7280;\">\n    {{ count }} file{{ plural_s }}\n    could not be attached to this email:\n    {{ names }}.\n    Ask {{ sender_name }} to share {{ it_them }} another way.\n  </p>",
        );
    }
    html_src.push_str(
        "\n  <p style=\"margin:0;font-size:12px;color:#6b7280;\">\n    Sent by {{ sender_name }}",
    );
    if !sender_address.is_empty() {
        html_src.push_str(" ({{ sender_address }})");
    }
    html_src.push_str(
        "\n    via BlissWork. Reply to this email to reach them directly.\n  </p>\n</body></html>",
    );

    // Text.
    let mut text_src = String::from("{{ body }}\n\n--\n");
    if n > 0 {
        text_src.push_str("{{ count }} file{{ plural_s }} could not be attached to this email: {{ names }}.\nAsk {{ sender_name }} to share {{ it_them }} another way.\n\n");
    }
    text_src.push_str("Sent by {{ sender_name }}");
    if !sender_address.is_empty() {
        text_src.push_str(" ({{ sender_address }})");
    }
    text_src.push_str(" via BlissWork.\nReply to this email to reach them directly.");
    (fill(&text_src, &ctx, false), fill(&html_src, &ctx, true))
}

// ---- action mail (reset, verify, deletion notice, billing) ----------------------------------------------------

const ACTION_HEAD: &str = r##"<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>{{ title }}</title>
  </head>
  <body style="margin:0;padding:0;background:#f4f5f7;font-family:Arial,Helvetica,sans-serif;color:#1a1a1a;">
    <table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="background:#f4f5f7;padding:32px 0;">
      <tr><td align="center">
        <table role="presentation" width="560" cellpadding="0" cellspacing="0"
               style="background:#ffffff;border-radius:12px;overflow:hidden;box-shadow:0 1px 4px rgba(0,0,0,0.08);">
          <tr><td style="padding:32px 40px 8px 40px;">
            <h1 style="margin:0 0 16px 0;font-size:22px;line-height:1.3;">{{ title }}</h1>
            <p style="margin:0 0 16px 0;font-size:15px;line-height:1.6;color:#444;">{{ lead }}</p>
          </td></tr>
          <tr><td align="center" style="padding:8px 40px 24px 40px;">
            <a href="{{ url }}"
               style="display:inline-block;background:#4f46e5;color:#ffffff;text-decoration:none;
                      font-size:16px;font-weight:bold;padding:14px 32px;border-radius:8px;">
              {{ button }}
            </a>
          </td></tr>
          <tr><td style="padding:0 40px 32px 40px;">
            <p style="margin:0 0 8px 0;font-size:13px;line-height:1.6;color:#666;">
              Or paste this link into your browser:
            </p>
            <p style="margin:0 0 20px 0;font-size:13px;line-height:1.6;word-break:break-all;">
              <a href="{{ url }}" style="color:#4f46e5;">{{ url }}</a>
            </p>
            <p style="margin:0;font-size:13px;line-height:1.6;color:#999;">{{ note }}</p>
          </td></tr>
"##;

const ACTION_TEXT: &str = "{{ title }}\n\n{{ lead }}\n\n{{ button }}:\n{{ url }}\n\n{{ note }}\n";

/// `_action_email`: the shared centred-card mail. `(text_body, html_body)`.
pub fn action_email(
    title: &str,
    lead: &str,
    button: &str,
    url: &str,
    note: &str,
    support_email: &str,
) -> (String, String) {
    let ctx = [
        ("title", title),
        ("lead", lead),
        ("button", button),
        ("url", url),
        ("note", note),
        ("support_email", support_email),
    ];
    let html_src = format!("{ACTION_HEAD}{FOOTER_HTML}{CARD_TAIL}");
    let text_src = format!("{ACTION_TEXT}{FOOTER_TEXT}");
    (
        fill(strip_one_newline(&text_src), &ctx, false),
        fill(strip_one_newline(&html_src), &ctx, true),
    )
}

pub fn render_password_reset_email(
    reset_url: &str,
    expires_at: &str,
    support_email: &str,
) -> (String, String) {
    let note = format!(
        "This link expires on {expires_at}. If you didn't request a password reset, you can safely ignore this email \u{2014} your password won't change."
    );
    action_email(
        "Reset your BlissWork password",
        "We received a request to reset your BlissWork password. Click the button below to choose a new one.",
        "Reset password",
        reset_url,
        &note,
        support_email,
    )
}

pub fn render_email_verification_email(
    verify_url: &str,
    expires_at: &str,
    support_email: &str,
) -> (String, String) {
    let note = format!(
        "This link expires on {expires_at}. If you didn't create a BlissWork account, you can safely ignore this email."
    );
    action_email(
        "Verify your BlissWork email",
        "Confirm this is your email address to finish securing your BlissWork account.",
        "Verify email",
        verify_url,
        &note,
        support_email,
    )
}

/// An Owner's deletion notice. `kind` is the auth-svc event type; `when` is the already formatted purge date
/// (or `"the end of the grace period"`). The button opens the app; the mail carries no cancel link.
pub fn render_org_delete_notice_email(
    kind: &str,
    org_name: &str,
    when: &str,
    web_origin: &str,
    support_email: &str,
) -> (String, String) {
    let (title, lead, note) = match kind {
        "org.delete_cancelled" => (
            "Organization deletion cancelled",
            format!("The scheduled deletion of {org_name} was cancelled. Nothing will be deleted."),
            "If you did not cancel it, sign in, review who has access, and change your password.",
        ),
        "org.delete_expiring" => (
            "Your organization will be deleted soon",
            format!(
                "{org_name} is scheduled for permanent deletion on {when} \u{2014} less than 48 hours from now. To keep it, sign in and cancel the deletion before then."
            ),
            "After that time the organization and everything in it cannot be recovered.",
        ),
        _ => (
            "Your organization is scheduled for deletion",
            format!(
                "{org_name} will be permanently deleted on {when} unless you cancel. You can cancel at any time before then in Settings \u{2192} Organization."
            ),
            "If you did not request this, sign in now, cancel the deletion, and change your password.",
        ),
    };
    action_email(
        title,
        &lead,
        "Open BlissWork",
        web_origin,
        note,
        support_email,
    )
}

// ---- support request ------------------------------------------------------------------------------------------

const SUPPORT_HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <title>BlissWork support request</title>
  </head>
  <body style="margin:0;padding:0;background:#f4f5f7;font-family:Arial,Helvetica,sans-serif;color:#1a1a1a;">
    <table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="background:#f4f5f7;padding:32px 0;">
      <tr><td align="center">
        <table role="presentation" width="560" cellpadding="0" cellspacing="0"
               style="background:#ffffff;border-radius:12px;overflow:hidden;box-shadow:0 1px 4px rgba(0,0,0,0.08);">
          <tr><td style="padding:32px 40px 8px 40px;">
            <h1 style="margin:0 0 16px 0;font-size:20px;line-height:1.3;">New support request</h1>
            <p style="margin:0 0 4px 0;font-size:13px;color:#666;">From: {{ username }} (org {{ org_id }})</p>
          </td></tr>
          <tr><td style="padding:8px 40px 32px 40px;">
            <p style="margin:0;font-size:15px;line-height:1.6;white-space:pre-wrap;">{{ message }}</p>
          </td></tr>
        </table>
      </td></tr>
    </table>
  </body>
</html>
"##;

const SUPPORT_TEXT: &str =
    "New BlissWork support request\nFrom: {{ username }} (org {{ org_id }})\n\n{{ message }}\n";

/// A Support-form submission for the support inbox (no button, no footer).
pub fn render_support_request_email(
    username: &str,
    org_id: &str,
    message: &str,
) -> (String, String) {
    let ctx = [
        ("username", username),
        ("org_id", org_id),
        ("message", message),
    ];
    (
        fill(strip_one_newline(SUPPORT_TEXT), &ctx, false),
        fill(strip_one_newline(SUPPORT_HTML), &ctx, true),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUP: &str = "support@example.com";

    #[test]
    fn escaping_matches_markupsafe() {
        assert_eq!(
            escape_html(r#"<a href="x">O'Brien & co</a>"#),
            "&lt;a href=&#34;x&#34;&gt;O&#39;Brien &amp; co&lt;/a&gt;"
        );
    }

    #[test]
    fn fill_is_single_pass() {
        assert_eq!(
            fill("{{ a }}|{{ b }}", &[("a", "{{ b }}"), ("b", "X")], false),
            "{{ b }}|X"
        );
    }

    #[test]
    fn text_is_not_escaped_html_is() {
        let (text, html) =
            render_invite_email("R&D <team>", "O'Brien", "https://x/y?a=1&b=2", "soon", SUP);
        assert!(text.contains("R&D <team>") && text.contains("O'Brien"));
        assert!(html.contains("R&amp;D &lt;team&gt;") && html.contains("a=1&amp;b=2"));
        assert!(
            !text.ends_with('\n') && !html.ends_with('\n'),
            "Jinja drops one trailing newline"
        );
        assert!(text.ends_with("Contact support@example.com"));
        assert!(!text.contains("{{") && !html.contains("{{"));
    }

    #[test]
    fn task_mail_conditionals() {
        let (t, h) = render_new_task_email("Ann", "T", "", "https://l", None, "", SUP);
        assert!(!t.contains("Assigned:") && !h.contains("Assigned "));
        assert!(t.starts_with("Ann assigned you a task on BlissWork.\n\nTitle: T\n"));
        let (t, _) = render_new_task_email(
            "Ann",
            "T",
            "D",
            "https://l",
            Some("ops"),
            "2026-11-12 05:00 UTC",
            SUP,
        );
        assert!(t.starts_with("Ann assigned a task to #ops on BlissWork.\n\nTitle: T\n\nD\n\n\nAssigned: 2026-11-12 05:00 UTC\n\nOpen in BlissWork: https://l"));
        assert!(t.contains("member of #ops"));
    }

    #[test]
    fn task_html_escapes_untrusted_content() {
        let (_, h) =
            render_new_task_email("A", "<script>x</script>", "<b>d</b>", "l", None, "", SUP);
        assert!(!h.contains("<script>") && h.contains("&lt;script&gt;"));
    }

    #[test]
    fn user_mail_names_skipped_files() {
        let (t, h) = render_user_mail(
            "hello <b>",
            "Jane",
            "jane@x.com",
            &["a.pdf".into(), "b.zip".into()],
        );
        assert!(t.starts_with("hello <b>\n\n--\n2 files could not be attached to this email: a.pdf, b.zip.\nAsk Jane to share them another way.\n\nSent by Jane (jane@x.com) via BlissWork."));
        assert!(h.contains("hello &lt;b&gt;") && h.contains("2 files"));
        let (t, _) = render_user_mail("x", "", "", &[]);
        assert_eq!(
            t,
            "x\n\n--\nSent by a BlissWork user via BlissWork.\nReply to this email to reach them directly."
        );
    }

    #[test]
    fn org_notice_kinds() {
        let (t, _) = render_org_delete_notice_email(
            "org.delete_requested",
            "Acme",
            "12 December 2026 at 05:00 UTC",
            "https://app",
            SUP,
        );
        assert!(t.contains(
            "Acme will be permanently deleted on 12 December 2026 at 05:00 UTC unless you cancel."
        ));
        let (t, _) =
            render_org_delete_notice_email("org.delete_expiring", "Acme", "x", "https://app", SUP);
        assert!(t.contains("less than 48 hours"));
        let (t, _) =
            render_org_delete_notice_email("org.delete_cancelled", "Acme", "x", "https://app", SUP);
        assert!(t.contains("Nothing will be deleted"));
    }

    #[test]
    fn support_request_has_no_footer() {
        let (t, h) = render_support_request_email("bob", "org-1", "help <me>");
        assert_eq!(
            t,
            "New BlissWork support request\nFrom: bob (org org-1)\n\nhelp <me>"
        );
        assert!(h.contains("help &lt;me&gt;") && !h.contains("Questions?"));
    }
}
