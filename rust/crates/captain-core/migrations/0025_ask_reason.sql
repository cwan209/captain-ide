-- Why the daemon raised a card (protocol 1.50), as a fixed code: its own cards were found again by
-- the words of their body. NULL on asks from agents and on older cards.
ALTER TABLE asks ADD COLUMN reason TEXT;
