-- Plaid's error code of a sign-in that failed there (ADR-0013 decision 5, issue #286). Such a sign-in ends as cancelled. A sign-in stored before this step has none.
ALTER TABLE sign_in_sessions ADD COLUMN error_code TEXT CHECK (error_code IS NULL OR state = 'cancelled');
