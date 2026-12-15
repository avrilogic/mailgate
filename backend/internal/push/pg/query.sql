-- name: UpsertSubscription :exec
INSERT INTO push_subscriptions (id, account_id, endpoint, p256dh, auth, user_agent, created_at)
VALUES ($1, $2, $3, $4, $5, $6, $7)
ON CONFLICT (endpoint) DO UPDATE SET account_id = EXCLUDED.account_id, p256dh = EXCLUDED.p256dh,
    auth = EXCLUDED.auth, user_agent = EXCLUDED.user_agent, created_at = EXCLUDED.created_at;

-- name: TrimSubscriptions :exec
-- Keeps the newest ones of an account.
DELETE FROM push_subscriptions p WHERE p.account_id = @account_id AND p.id NOT IN (
    SELECT k.id FROM push_subscriptions k WHERE k.account_id = @account_id ORDER BY k.created_at DESC LIMIT @keep);

-- name: DeleteSubscription :exec
DELETE FROM push_subscriptions WHERE account_id = $1 AND endpoint = $2;

-- name: SubscriptionsOf :many
SELECT * FROM push_subscriptions WHERE account_id = $1;

-- name: DeleteSubscriptionByID :exec
DELETE FROM push_subscriptions WHERE id = $1;
