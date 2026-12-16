ALTER TABLE extension ADD COLUMN webhook_token TEXT;

UPDATE extension SET webhook_token = lower(hex(randomblob(4))) || '-' || lower(hex(randomblob(2))) || '-4' || substr(lower(hex(randomblob(2))), 2) || '-a' || substr(lower(hex(randomblob(2))), 2) || '-' || lower(hex(randomblob(6))) WHERE webhook_token IS NULL;

CREATE UNIQUE INDEX extension_webhook_token_index ON extension(webhook_token);

CREATE TRIGGER extension_webhook_token_default AFTER INSERT ON extension WHEN NEW.webhook_token IS NULL BEGIN
  UPDATE extension SET webhook_token = lower(hex(randomblob(4))) || '-' || lower(hex(randomblob(2))) || '-4' || substr(lower(hex(randomblob(2))), 2) || '-a' || substr(lower(hex(randomblob(2))), 2) || '-' || lower(hex(randomblob(6))) WHERE id = NEW.id;
END;
