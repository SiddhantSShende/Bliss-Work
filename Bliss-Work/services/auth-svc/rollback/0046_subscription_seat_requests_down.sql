-- Rollback of 0046. Run by hand, never by the startup runner. Only with the previous auth-svc release: the receiver of this
-- release refuses a seat purchase without its request row. Pending requests are lost; capacity already granted stays.
DROP TABLE IF EXISTS subscription_seat_requests;
DELETE FROM billing_handover_tokens WHERE purpose = 'add_seats';
ALTER TABLE billing_handover_tokens DROP CONSTRAINT IF EXISTS billing_handover_tokens_purpose_check;
ALTER TABLE billing_handover_tokens ADD CONSTRAINT billing_handover_tokens_purpose_check
    CHECK (purpose IN ('checkout', 'manage'));
