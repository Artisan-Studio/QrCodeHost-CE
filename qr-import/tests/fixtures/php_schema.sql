-- RECONSTRUCTED, NOT AUTHORITATIVE.
--
-- The PHP app ships no .sql file (the schema lives inside its database docker
-- image). This was reconstructed from how the PHP code uses the tables:
-- src/lib/Users/Users.php, src/authenticate.php, src/read.php,
-- src/lib/Qrcode/Qrcode.php, src/lib/DynamicQrcode/DynamicQrcode.php,
-- src/lib/StaticQrcode/StaticQrcode.php, src/dynamic_qrcodes.php,
-- src/static_qrcodes.php. Column types/lengths/defaults are guesses; only the
-- column NAMES and the value conventions are taken from the code. A real
-- deployment may differ (extra columns, other types, other collation); the
-- importer only reads the columns listed in its SELECTs.
--
-- Table prefix: DATABASE_PREFIX ('qr_' by default in environment.php, '' in
-- docker-compose). This file uses 'qr_'.
-- DATABASE_CHARSET defaults to utf8 (= utf8mb3): no 4-byte characters.

CREATE TABLE `qr_users` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `username` varchar(255) NOT NULL,
  `password` varchar(255) NOT NULL,          -- password_hash(): bcrypt $2y$
  `type` varchar(16) NOT NULL,               -- 'super' | 'admin' | 'user'
  `series_id` varchar(255) DEFAULT NULL,     -- remember-me (NOT imported)
  `remember_token` varchar(255) DEFAULT NULL,-- remember-me (NOT imported)
  `expires` datetime DEFAULT NULL,           -- remember-me (NOT imported)
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8;

CREATE TABLE `qr_dynamic_qrcodes` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `id_owner` int(11) DEFAULT NULL,
  `filename` varchar(255) NOT NULL,          -- htmlspecialchars(ENT_QUOTES)
  `identifier` varchar(16) NOT NULL,         -- randomString(rand(5,8)), [A-Za-z0-9]
  `link` text NOT NULL,                      -- htmlspecialchars(ENT_QUOTES)
  `qrcode` varchar(300) NOT NULL,            -- "<filename>.<format>" (saved image)
  `format` varchar(10) NOT NULL,             -- png|jpg|gif|svg|svgbw|eps
  `state` varchar(10) NOT NULL DEFAULT 'enable', -- 'enable' | 'disable'
  `scan` int(11) NOT NULL DEFAULT 0,
  `created_at` datetime DEFAULT NULL,
  `updated_at` timestamp NOT NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  `created_by` int(11) DEFAULT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8;

CREATE TABLE `qr_static_qrcodes` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `id_owner` int(11) DEFAULT NULL,
  `filename` varchar(255) NOT NULL,          -- htmlspecialchars(ENT_QUOTES)
  `type` varchar(16) NOT NULL,               -- text,email,phone,sms,whatsapp,skype,location,vcard,event,bookmark,wifi,paypal,bitcoin,2fa
  `content` text NOT NULL,                   -- htmlspecialchars() of an HTML DISPLAY fragment (not the payload)
  `qrcode` varchar(300) NOT NULL,
  `format` varchar(10) NOT NULL,
  `created_at` datetime DEFAULT NULL,
  `updated_at` timestamp NOT NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),
  `created_by` int(11) DEFAULT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8;
