package consumer

import (
	"context"
	"encoding/json"
	"fmt"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"

	"github.com/task-board/notification-svc/internal/events"
)

// billingNoticeEvent is the part of auth-svc's billing.notice event this
// consumer reads. The recipient's email address is never on this topic
// (auth-svc strips it; only email-worker fetches it). One event per recipient.
type billingNoticeEvent struct {
	Type            string `json:"type"`
	EventID         string `json:"eventId"`
	OrgID           string `json:"orgId"`
	OrgName         string `json:"orgName"`
	Kind            string `json:"kind"`
	RecipientUserID string `json:"recipientUserId"`
	PeriodEnd       string `json:"periodEnd"`
	TrialEndsAt     string `json:"trialEndsAt"`
	SuspendAt       string `json:"suspendAt"`
	DeleteAt        string `json:"deleteAt"`
	MemberLimit     *int   `json:"memberLimit"`
	Renewal         bool   `json:"renewal"`
}

// billingNotice writes the in-app notice for one owner/admin. An event with no
// recipientUserId is a platform-owner alert: email only, nothing to write here.
// Dedup is per (event, recipient) through the shared claim, so redelivery
// creates nothing new.
func (c *Consumer) billingNotice(ctx context.Context, tx pgx.Tx, value []byte) error {
	var ev billingNoticeEvent
	if err := json.Unmarshal(value, &ev); err != nil {
		c.log.Warn("unparseable billing notice", "error", err)
		return errMalformed
	}
	if ev.RecipientUserID == "" {
		return nil // platform alert: no workspace user to notify
	}
	for _, id := range []string{ev.EventID, ev.OrgID, ev.RecipientUserID} {
		if _, err := uuid.Parse(id); err != nil {
			c.log.Warn("billing notice with an invalid id, dead-lettering", "kind", ev.Kind)
			return errMalformed
		}
	}
	dedupID := uuid.NewSHA1(uuid.NameSpaceURL, []byte(ev.EventID+":"+ev.RecipientUserID)).String()
	return c.create(ctx, tx, notification{
		sourceEventID: ev.EventID,
		dedupEventID:  dedupID,
		sourceType:    ev.Type,
		orgID:         ev.OrgID,
		recipientID:   ev.RecipientUserID,
		kind:          events.KindSubscriptionNotice,
		text:          billingNoticeText(ev),
	})
}

func fmtWhen(iso, fallback string) string {
	if t, err := time.Parse(time.RFC3339, iso); err == nil {
		return t.UTC().Format("2 January 2006")
	}
	return fallback
}

func billingNoticeText(ev billingNoticeEvent) string {
	org := ev.OrgName
	if org == "" {
		org = "Your organization"
	}
	end := fmtWhen(ev.PeriodEnd, "the end of the period")
	trial := fmtWhen(ev.TrialEndsAt, "the end of the trial")
	suspend := fmtWhen(ev.SuspendAt, "soon")
	del := fmtWhen(ev.DeleteAt, "the scheduled date")
	switch ev.Kind {
	case "TRIAL_STARTED":
		return fmt.Sprintf("Your 7-day free trial has started. %s can use BlissWork free until %s.", org, trial)
	case "TRIAL_FINAL_DAY":
		return fmt.Sprintf("Your trial ends within 24 hours (%s). Upgrade in Settings → Subscription to keep going.", trial)
	case "TRIAL_EXPIRED":
		return fmt.Sprintf("Your trial has ended. %s will be suspended on %s unless you upgrade.", org, suspend)
	case "PAYMENT_SUCCEEDED":
		if ev.Renewal {
			return fmt.Sprintf("Renewal payment received. %s is active until %s.", org, end)
		}
		return fmt.Sprintf("Payment received. %s is active until %s.", org, end)
	case "RENEWAL_REMINDER":
		return fmt.Sprintf("Your subscription renews on %s.", end)
	case "RENEWAL_DUE":
		return fmt.Sprintf("Your renewal is due. %s will be suspended on %s if payment is not received.", org, suspend)
	case "PAYMENT_FAILED":
		return "A payment failed. Update your payment method in Settings → Subscription to avoid suspension."
	case "SUSPENDED":
		return fmt.Sprintf("%s is suspended. Renew in Settings → Subscription; your data will be deleted on %s otherwise.", org, del)
	case "DELETION_WARNING":
		return fmt.Sprintf("Final warning: %s will be permanently deleted on %s unless the subscription is renewed.", org, del)
	case "REACTIVATED":
		return fmt.Sprintf("The subscription for %s is active again.", org)
	case "CANCELLATION_SCHEDULED":
		return fmt.Sprintf("Your subscription will end on %s. It keeps working until then.", end)
	case "REFUNDED":
		return "A refund was issued. Details are in billing history."
	case "OVER_LIMIT":
		return "You have more active members than seats. No new members can be invited until you add seats or deactivate members."
	}
	return "There is an update to your subscription."
}
