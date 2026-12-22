-- Rollback of 0047. Run by hand, never by the startup runner. Loses the re-processing history only; events and their outcomes stay.
DROP TABLE IF EXISTS billing_event_attempts;
