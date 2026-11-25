//! Route table. Every route registered here is implemented; routes that are not ported yet are NOT registered (an unknown path
//! answers the 404 envelope), and the migration doc lists them (`docs/migration/rust/auth-svc-migration.md`).
//!
//! STATUS: written without a compiler; never compiled or executed.

pub mod account;
pub mod admin;
pub mod admin_reads;
pub mod auth;
pub mod billing;
pub mod captcha;
pub mod internal;
pub mod invites;
pub mod invites_batch;
pub mod members;
pub mod mfa;
pub mod org;
pub mod orgs;
pub mod ownership;
pub mod public;
pub mod sessions;
pub mod super_admin;

use axum::Router;
use axum::routing::{delete, get, patch, post};

use crate::error::{method_not_allowed, not_found_fallback};
use crate::state::AppState;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/.well-known/jwks.json", get(public::jwks))
        .route("/healthz", get(public::healthz))
        .route("/readyz", get(public::readyz))
        .route("/metrics", get(public::metrics))
        .route("/auth/login", post(auth::login))
        .route("/auth/captcha", get(captcha::get_captcha))
        .route("/admin/v1/me", get(admin::admin_me))
        .route("/admin/v1/audit", get(admin::audit_log))
        .route("/admin/v1/audit/verify", get(admin::audit_verify))
        .route(
            "/admin/v1/exemptions",
            get(admin::list_exemptions).post(admin::create_exemption_route),
        )
        .route(
            "/admin/v1/exemptions/check",
            post(admin::check_exemption_route),
        )
        .route(
            "/admin/v1/exemptions/{exemption_id}/revoke",
            post(admin::revoke_exemption_route),
        )
        .route(
            "/admin/v1/exemptions/{exemption_id}/audit",
            get(admin::exemption_audit),
        )
        .route(
            "/admin/v1/monitoring/overview",
            get(admin_reads::monitoring_overview),
        )
        .route(
            "/admin/v1/monitoring/services",
            get(admin_reads::monitoring_services),
        )
        .route(
            "/admin/v1/monitoring/timeseries",
            get(admin_reads::monitoring_timeseries),
        )
        .route(
            "/admin/v1/monitoring/alerts",
            get(admin_reads::monitoring_alerts),
        )
        .route(
            "/admin/v1/monitoring/links",
            get(admin_reads::monitoring_links),
        )
        .route("/admin/v1/overview", get(admin_reads::overview))
        .route("/admin/v1/users", get(admin_reads::users))
        .route("/admin/v1/workspaces", get(admin_reads::workspaces))
        .route(
            "/admin/v1/workspaces/{workspace_id}",
            get(admin_reads::workspace_detail),
        )
        .route("/admin/v1/platforms", get(admin_reads::platforms))
        .route("/admin/v1/credits", get(admin_reads::credits))
        .route("/admin/v1/ledger", get(admin_reads::ledger))
        .route("/admin/v1/modules", get(admin_reads::modules))
        .route("/admin/v1/geo", get(admin_reads::geo))
        .route("/admin/v1/visitors", get(admin_reads::visitors))
        .route("/admin/v1/downloads", get(admin_reads::downloads))
        .route("/admin/v1/trials", get(admin_reads::trials))
        .route("/admin/v1/currency", get(admin_reads::currency))
        .route("/admin/v1/social", get(admin_reads::social))
        .route("/admin/v1/alerts", get(admin_reads::list_alerts))
        .route("/admin/v1/alerts/scan", post(admin_reads::scan_alerts))
        .route(
            "/admin/v1/alerts/settings",
            patch(admin_reads::update_alert_settings),
        )
        .route(
            "/admin/v1/alerts/{alert_id}/ack",
            post(admin_reads::acknowledge_alert),
        )
        .route(
            "/admin/v1/alerts/{alert_id}/resolve",
            post(admin_reads::resolve_alert),
        )
        .route("/admin/v1/integrations", get(admin_reads::integrations))
        .route(
            "/admin/v1/integrations/{provider}",
            patch(admin_reads::update_integration),
        )
        .route(
            "/admin/v1/settings",
            get(admin_reads::get_admin_settings).patch(admin_reads::update_admin_settings),
        )
        .route("/admin/v1/export/users.csv", get(admin_reads::export_users))
        .route(
            "/admin/v1/export/workspaces.csv",
            get(admin_reads::export_workspaces),
        )
        .route(
            "/admin/v1/export/ledger.csv",
            get(admin_reads::export_ledger),
        )
        .route("/admin/v1/export/audit.csv", get(admin_reads::export_audit))
        .route(
            "/auth/super-admin/login",
            post(super_admin::super_admin_login),
        )
        .route("/auth/super-admin/me", get(super_admin::super_admin_me))
        .route("/auth/support", post(super_admin::submit_support_request))
        .route("/auth/billing/status", get(billing::billing_status))
        .route("/auth/billing/handover", post(billing::handover))
        .route("/auth/billing/refresh", post(billing::refresh))
        .route(
            "/auth/billing/donations/availability",
            get(billing::donation_availability),
        )
        .route(
            "/auth/billing/donations/handover",
            post(billing::donation_handover),
        )
        .route(
            "/v1/integrations/aeiv/billing/webhook",
            post(billing::aeiv_webhook),
        )
        .route("/auth/orgs", post(orgs::create_org))
        .route("/auth/orgs/{org_id}/leave", post(members::leave_org))
        .route("/auth/members", get(members::list_members))
        .route("/auth/members/{user_id}/role", patch(members::change_role))
        .route(
            "/auth/members/{user_id}/deactivate",
            post(members::deactivate_member),
        )
        .route(
            "/auth/members/{user_id}/reactivate",
            post(members::reactivate_member),
        )
        .route("/auth/members/{user_id}", delete(members::remove_member))
        .route(
            "/auth/members/{user_id}/sessions",
            get(members::list_member_sessions),
        )
        .route(
            "/auth/members/{user_id}/sessions/{family_id}",
            delete(members::revoke_member_session),
        )
        .route("/auth/audit", get(members::list_audit))
        .route(
            "/auth/invites",
            post(invites::create_invite).get(invites::list_invites),
        )
        .route("/auth/invites/verify", get(invites::verify_invite))
        .route("/auth/invites/accept", post(invites::accept_invite))
        .route(
            "/auth/invites/batch",
            post(invites_batch::create_invite_batch),
        )
        .route(
            "/auth/invites/import/parse",
            post(invites_batch::parse_invite_import),
        )
        .route("/auth/invites/{invite_id}", delete(invites::revoke_invite))
        .route("/auth/org", get(org::get_org))
        .route("/auth/org/delete", post(org::request_delete))
        .route("/auth/org/delete/cancel", post(org::cancel_delete))
        .route(
            "/auth/org/mfa",
            get(org::get_mfa_settings).post(org::set_mfa_settings),
        )
        .route(
            "/auth/org/ownership/transfer",
            post(ownership::transfer_ownership),
        )
        .route("/auth/password/forgot", post(account::forgot_password))
        .route(
            "/auth/password/reset/verify",
            get(account::verify_reset_token),
        )
        .route("/auth/password/reset", post(account::reset_password))
        .route("/auth/password/change", post(account::change_password))
        .route(
            "/auth/email/verify/peek",
            get(account::peek_email_verification),
        )
        .route("/auth/email/verify", post(account::verify_email))
        .route("/auth/email/resend", post(account::resend_verification))
        .route("/auth/mfa/totp/enroll/start", post(mfa::enroll_start))
        .route("/auth/mfa/totp/enroll/confirm", post(mfa::enroll_confirm))
        .route(
            "/auth/mfa/totp/backup-codes/regenerate",
            post(mfa::regenerate_backup_codes),
        )
        .route("/auth/mfa/challenge/verify", post(mfa::challenge_verify))
        .route("/auth/mfa/disable", post(mfa::disable_mfa))
        .route(
            "/internal/users/{user_id}",
            get(internal::internal_get_user),
        )
        .route(
            "/internal/audit/verify/{org_id}",
            get(internal::verify_audit),
        )
        .route(
            "/internal/keys/rotate/{org_id}",
            post(internal::rotate_org_dek),
        )
        .route(
            "/internal/users/reproject/{org_id}",
            post(internal::reproject_org_users),
        )
        .route(
            "/internal/v1/orgs/{org_id}/admins",
            get(internal::internal_org_admins),
        )
        .route(
            "/internal/v1/orgs/{org_id}/entitlement",
            get(internal::internal_org_entitlement),
        )
        .route(
            "/internal/outbox-events/{outbox_id}",
            get(internal::internal_outbox_event),
        )
        .route(
            "/internal/v1/admin/exemptions/check",
            post(crate::exemptions::check_exemption_internal),
        )
        .route(
            "/internal/audit/file-events",
            post(internal::record_file_events),
        )
        .route(
            "/internal/audit/org-setting-events",
            post(internal::record_org_setting_events),
        )
        .route("/auth/refresh", post(auth::refresh))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/orgs/mine", get(auth::my_orgs))
        .route("/auth/orgs/{org_id}/switch", post(auth::switch_org))
        .route("/auth/me", get(auth::me).patch(auth::update_me))
        .route("/auth/directory", get(auth::directory))
        .route("/auth/users", get(auth::users_by_ids))
        .route("/auth/users/{user_id}", get(auth::get_user))
        .route("/auth/sessions", get(sessions::list_sessions))
        .route(
            "/auth/sessions/revoke-others",
            post(sessions::revoke_other_sessions),
        )
        .route(
            "/auth/sessions/{family_id}",
            delete(sessions::revoke_session),
        )
        .fallback(not_found_fallback)
        .method_not_allowed_fallback(method_not_allowed)
        .with_state(state)
}
