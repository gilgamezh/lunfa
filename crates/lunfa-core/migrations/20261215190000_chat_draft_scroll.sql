-- Schema 5 (#41): what this device keeps per chat for the UI, never sent anywhere: the
-- unsent draft, and where the timeline was scrolled to (a message and the pixel offset
-- of its top from the view's top), so reopening a chat puts both back.
ALTER TABLE chats ADD COLUMN draft TEXT;
ALTER TABLE chats ADD COLUMN scroll_message TEXT;
ALTER TABLE chats ADD COLUMN scroll_offset_px INTEGER;
