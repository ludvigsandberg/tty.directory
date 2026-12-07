-- M6.5 (D32): single-user apps are in scope; record whether an app is multi-user.
-- Every existing row was admitted under the old "shared live with other users" rule, so
-- all of them are multi-user. New rows always set it explicitly: the kind's default for
-- mud, bbs and pubnix, a required yes/no for ssh-app and other (domain::validate).
ALTER TABLE apps ADD COLUMN multi_user INTEGER NOT NULL DEFAULT 1
  CHECK (multi_user IN (0, 1));
