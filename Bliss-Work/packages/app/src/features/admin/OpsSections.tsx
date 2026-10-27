/**
 * Barrel re-export for AdminPanel.tsx's Operations tab sections. Each section
 * (alerts, audit, integrations, settings) is unrelated to the others and
 * lives in its own file — kept here as a single import path so AdminPanel.tsx
 * didn't need to change.
 */
export { AlertsSection } from "./OpsAlertsSection";
export { AuditSection } from "./OpsAuditSection";
export { IntegrationsSection } from "./OpsIntegrationsSection";
export { SettingsSection } from "./OpsSettingsSection";
