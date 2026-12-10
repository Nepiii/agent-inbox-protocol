-- The usage collector's only table (Decision 005, section 3d): monthly counters, nothing per
-- report and no combination of values. Keys come only from the collector's fixed allowlists.
CREATE TABLE IF NOT EXISTS counters (
  source TEXT NOT NULL CHECK (source IN ('reports', 'site')),
  period TEXT NOT NULL CHECK (length(period) = 7),
  key TEXT NOT NULL CHECK (length(key) <= 96),
  n INTEGER NOT NULL CHECK (n >= 1),
  PRIMARY KEY (source, period, key)
) STRICT;
