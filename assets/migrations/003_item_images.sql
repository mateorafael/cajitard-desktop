-- 003: product pictures. image_path = file in app storage (compressed ~512px JPEG); art = built-in illustration key or emoji.
ALTER TABLE items ADD COLUMN image_path TEXT;
ALTER TABLE items ADD COLUMN art TEXT;
ALTER TABLE categories ADD COLUMN art TEXT;
