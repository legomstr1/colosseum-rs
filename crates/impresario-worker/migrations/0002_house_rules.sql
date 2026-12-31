-- The house rules a game was played with (ids from game_config.yml), needed
-- to replay it.
ALTER TABLE games ADD COLUMN house_rules TEXT NOT NULL DEFAULT '[]';
