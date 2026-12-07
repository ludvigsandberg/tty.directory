-- M8: claims, owner controls, admin.

-- Point 1 (M8 plan): a dormant state set by the owner sticks. The scheduler's "first ok
-- check revives a dormant app" rule (§5) skips these; only the owner or the admin sets
-- them live again. Probes continue at the dormant interval.
ALTER TABLE apps ADD COLUMN dormant_by_owner INTEGER NOT NULL DEFAULT 0
  CHECK (dormant_by_owner IN (0, 1));

-- Due transfers are looked up every minute.
CREATE INDEX claims_pending ON claims (pending_transfer_until)
  WHERE pending_transfer_until IS NOT NULL;
