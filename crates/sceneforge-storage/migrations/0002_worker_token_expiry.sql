-- Short-lived worker credentials (PRD Section 24).
ALTER TABLE workers ADD COLUMN token_expires_at TEXT;
