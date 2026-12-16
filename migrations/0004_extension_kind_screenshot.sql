-- Allow extension kind screenshot by editing the CHECK in place (no table rebuild, so no cascade deletes).
PRAGMA writable_schema = ON;
UPDATE sqlite_master SET sql = replace(sql, '''secure'',''static''', '''screenshot'',''secure'',''static''') WHERE type = 'table' AND name = 'extension' AND sql NOT LIKE '%''screenshot''%';
PRAGMA writable_schema = RESET;
