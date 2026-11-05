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

// orgDeleteEvent is the part of auth-svc's org.delete_* events this consumer reads.
// The Owner's email address is never on this topic (auth-svc strips it; only
// email-worker fetches it), and nothing here can change ownership or the deletion.
type orgDeleteEvent struct {
	Type        string `json:"type"`
	EventID     string `json:"eventId"`
	OrgID       string `json:"orgId"`
	OwnerUserID string `json:"ownerUserId"`
	OrgName     string `json:"orgName"`
	PurgeAfter  string `json:"purgeAfter"`
}

// orgDeleteNotice writes the in-app notice for a scheduled / cancelled /
// about-to-expire organization deletion.
//
// Recipient: the Owner. If the event names none (an org whose Owner is gone),
// the org's admins are informed instead — information only, so a missing Owner
// never silences the warning. Dedup is per (event, recipient) through the
// shared consumed_events claim, so redelivery creates nothing new.
func (c *Consumer) orgDeleteNotice(ctx context.Context, tx pgx.Tx, value []byte) error {
	var ev orgDeleteEvent
	if err := json.Unmarshal(value, &ev); err != nil {
		c.log.Warn("unparseable org delete notice", "error", err)
		return errMalformed
	}
	if _, err := uuid.Parse(ev.EventID); err != nil {
		c.log.Warn("org delete notice without a valid eventId, dead-lettering", "type", ev.Type)
		return errMalformed
	}
	if _, err := uuid.Parse(ev.OrgID); err != nil {
		c.log.Warn("org delete notice without a valid orgId, dead-lettering", "type", ev.Type)
		return errMalformed
	}

	recipients := []string{}
	ownerless := ev.OwnerUserID == ""
	if !ownerless {
		recipients = append(recipients, ev.OwnerUserID)
	} else {
		admins, err := c.lookupAdmins(ctx, ev.OrgID)
		if err != nil {
			return err // transient: redeliver, never dead-letter
		}
		recipients = admins
		if len(recipients) == 0 {
			c.log.Warn("org delete notice has nobody to tell: no owner and no admins", "orgId", ev.OrgID, "type", ev.Type)
			return nil
		}
	}

	kind, text := orgDeleteText(ev, ownerless)
	for _, recipientID := range recipients {
		if recipientID == "" {
			continue
		}
		dedupID := uuid.NewSHA1(uuid.NameSpaceURL, []byte(ev.EventID+":"+recipientID)).String()
		if err := c.create(ctx, tx, notification{
			sourceEventID: ev.EventID,
			dedupEventID:  dedupID,
			sourceType:    ev.Type,
			orgID:         ev.OrgID,
			recipientID:   recipientID,
			kind:          kind,
			text:          text,
		}); err != nil {
			return err
		}
	}
	return nil
}

func orgDeleteText(ev orgDeleteEvent, ownerless bool) (kind, text string) {
	name := ev.OrgName
	if name == "" {
		name = "Your organization"
	}
	when := "the end of the grace period"
	if t, err := time.Parse(time.RFC3339, ev.PurgeAfter); err == nil {
		when = t.UTC().Format("2 January 2006 at 15:04 UTC")
	}
	switch ev.Type {
	case events.TypeOrgDeleteCancelled:
		return events.KindOrgDeleteCancelled, fmt.Sprintf("The deletion of %s was cancelled. Nothing will be deleted.", name)
	case events.TypeOrgDeleteExpiring:
		if ownerless {
			return events.KindOrgDeleteExpiring, fmt.Sprintf("%s is scheduled for permanent deletion on %s and has no owner on record. Contact support if this is unexpected.", name, when)
		}
		return events.KindOrgDeleteExpiring, fmt.Sprintf("%s will be permanently deleted on %s — less than 48 hours from now. Cancel it in Settings → Organization to keep it.", name, when)
	default:
		if ownerless {
			return events.KindOrgDeleteRequested, fmt.Sprintf("%s is scheduled for permanent deletion on %s.", name, when)
		}
		return events.KindOrgDeleteRequested, fmt.Sprintf("%s will be permanently deleted on %s unless you cancel it in Settings → Organization.", name, when)
	}
}
