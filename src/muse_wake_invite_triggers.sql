-- These are complete static statements. Split on the separator, not
-- semicolons within SQLite trigger bodies.
CREATE TRIGGER IF NOT EXISTS muse_wake_retire_changed_grant
AFTER UPDATE OF permission, since_seq ON room_grants
WHEN NEW.permission IS NOT OLD.permission OR NEW.since_seq IS NOT OLD.since_seq
BEGIN
  DELETE FROM muse_wake_room_invites WHERE agent_id=OLD.id AND room_id=OLD.room_id;
END;
-- next-trigger
CREATE TRIGGER IF NOT EXISTS muse_wake_retire_deleted_grant
AFTER DELETE ON room_grants
BEGIN
  DELETE FROM muse_wake_room_invites WHERE agent_id=OLD.id AND room_id=OLD.room_id;
END;
-- next-trigger
CREATE TRIGGER IF NOT EXISTS muse_wake_retire_archived_room
AFTER UPDATE OF archived ON rooms
WHEN NEW.archived=1 AND OLD.archived=0
BEGIN
  DELETE FROM muse_wake_room_invites WHERE room_id=OLD.id;
END;
-- next-trigger
CREATE TRIGGER IF NOT EXISTS muse_wake_retire_opened_room
AFTER UPDATE OF visibility ON room_policy
WHEN OLD.visibility='private' AND NEW.visibility<>'private'
BEGIN
  DELETE FROM muse_wake_room_invites WHERE room_id=OLD.room_id;
END;
-- next-trigger
CREATE TRIGGER IF NOT EXISTS muse_wake_retire_replaced_binding
AFTER UPDATE OF approval, chat_hash ON muse_service_routes
WHEN NEW.approval IS NOT OLD.approval OR NEW.chat_hash IS NOT OLD.chat_hash
BEGIN
  DELETE FROM muse_wake_room_invites WHERE channel_id=OLD.channel_id;
END;
-- next-trigger
CREATE TRIGGER IF NOT EXISTS muse_wake_record_used_room
AFTER INSERT ON muse_service_routes
BEGIN
  INSERT OR IGNORE INTO muse_wake_room_history(agent_id,room_id)
    SELECT NEW.agent_id,room_id FROM inbox_channels WHERE channel_id=NEW.channel_id;
END;
