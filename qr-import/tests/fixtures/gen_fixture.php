<?php
// Generates php_fixture.sql + php_fixture.json exactly the way the PHP app
// would have stored the rows: password_hash(), htmlspecialchars(ENT_QUOTES),
// and the sData / sContent templates copied from
// src/lib/StaticQrcode/StaticQrcode.php.
//
//   php gen_fixture.php   (run in this directory; bcrypt salts differ per run)
//
// The JSON additionally carries each static code's true PHP payload
// ("expected_payload") and the plaintext passwords ("plain"): the tests
// compare the importer's reconstruction with it.

function enc($s) { return htmlspecialchars($s, ENT_QUOTES, 'UTF-8'); }
function q($v) {
    if ($v === null) return 'NULL';
    if (is_int($v)) return (string)$v;
    return "'" . str_replace(["\\", "'"], ["\\\\", "''"], $v) . "'";
}

$users = [
  [1, 'root',            'root-pass-1',  'super'],
  [2, 'alice',           'alice-pw-22',  'admin'],
  [3, 'bob@example.com', 'bob-pw-333',   'user'],
  [4, 'Bob Smith',       'smith pw 44',  'user'],
  [5, 'Alice',           'alice2-pw-5',  'user'],   // case-collides with #2
  [6, 'J\u{f6}rg',       'jorg-pw-666',  'user'],
];
$users[5][1] = "J\u{f6}rg";

$dynamic = [
  // id, owner, filename, identifier, link, format, state, scan, created, updated, by
  [1, 2,    "Shop & Caf\u{e9} \"door\"", 'Ab3Zk',    'https://example.com/page?a=1&b=2',  'png', 'enable',  42, '2023-06-15 14:30:00', '2023-06-16 08:00:00', 1],
  [2, null, 'Old menu',                  'Qwe12345', 'https://example.org/off',           'svg', 'disable', 7,  '2022-12-01 09:15:30', '2022-12-01 09:15:30', 2],
  [3, null, 'Evil',                      'bad001',   'javascript:alert(1)',               'png', 'enable',  0,  '2023-01-01 00:00:00', '2023-01-01 00:00:00', 1],
  [4, 99,   'Orphan owner',              'orph1',    'https://example.com/o',             'jpg', 'enable',  3,  '2024-03-31 02:30:00', '2024-03-31 02:30:00', 77],
  [5, null, 'Duplicate',                 'Ab3Zk',    'https://example.com/dup',           'png', 'enable',  0,  '2023-07-01 10:00:00', '2023-07-01 10:00:00', 1],
  [6, 3,    "It's \"quoted\" <b>",       'u9Xy',     "https://example.com/it's?x=<1>&y=\"2\"", 'svgbw', 'enable', 1, '2024-10-27 02:30:00', '2024-10-27 02:30:00', 3],
];

$S = fn($t) => '<strong>' . $t . ':</strong> ';
$statics = [];
$add = function($id, $owner, $name, $type, $sData, $sContent, $fmt, $created, $by) use (&$statics) {
    $statics[] = [$id, $owner, $name, $type, $sData, $sContent, $fmt, $created, $by];
};
$add(1, 2, 'Greeting', 'text', "Hello & <World> \u{2603} it's \"q\"\nline2",
     '<strong>Text:</strong> ' . "Hello & <World> \u{2603} it's \"q\"\nline2", 'png', '2023-02-02 12:00:00', 1);
$add(2, null, 'Mail', 'email', 'MATMSG:TO:a@b.test;SUB:Hi & bye;BODY:A "body";',
     '<strong>Email:</strong> a@b.test<br><strong>Subject:</strong> Hi & bye<br><strong>Message:</strong> A "body"', 'png', '2023-02-03 12:00:00', 1);
$add(3, null, 'Call', 'phone', 'TEL:447700900123',
     '<strong>Phone number:</strong> 447700900123', 'svg', '2023-02-04 12:00:00', 2);
$add(4, 3, 'Home wifi', 'wifi', "WIFI:T:WPA;S:Caf\u{e9} & Co;P:p'w\"1;",
     "<strong>Encryption:</strong> WPA<br><strong>SSID:</strong> Caf\u{e9} & Co<br><strong>Password:</strong> p'w\"1", 'png', '2023-02-05 12:00:00', 1);
$add(5, null, 'Contact', 'vcard', "BEGIN:VCARD\nVERSION:3.0\nFN:Jo Doe\nEND:VCARD",
     '<div class="row"><div class="col-sm-4"><strong>Full name:</strong> Jo Doe<br><strong>Nickname:</strong> jd<br><strong>Email:</strong> jo@x.test<br><strong>Website:</strong> https://jo.test</div><div class="col-sm-4"><strong>Company:</strong> Acme<br><strong>Role:</strong> Dev<br><strong>Categories:</strong> a<br><strong>Note:</strong> n</div><div class="col-sm-4"><strong>Phone:</strong> 1<br><strong>Home Phone:</strong> 2<br><strong>Work phone:</strong> 3<br><strong>Address:</strong> 1 Main St&nbsp;Town&nbsp;12345&nbsp;ST</div></div>',
     'gif', '2023-02-06 12:00:00', 1);
$label = rawurlencode('Example:alice@google.com'); $issuer = rawurlencode('My Corp');
$add(6, null, '2FA', '2fa', 'otpauth://totp/' . $label . '?secret=JBSWY3DPEHPK3PXP&issuer=' . $issuer,
     '<strong>Type:</strong> totp<br><strong>Secret:</strong> JBSWY3DPEHPK3PXP<br><strong>Label:</strong> ' . rawurldecode($label) . '<br><strong>Issuer:</strong> ' . rawurldecode($issuer),
     'png', '2023-02-07 12:00:00', 1);
$add(7, null, 'Pay', 'paypal',
     'https://www.paypal.com/webapps/xorouter?cmd=_xclick&business=m@x.test&item_name=Cup&item_number=7&amount=9.99&currency_code=EUR&shipping=1&tax_rate=20',
     '<div class="row"><div class="col-sm-4"><strong>Payment type:</strong> _xclick<br><strong>Email:</strong> m@x.test<br><strong>Item name:</strong> Cup<br><strong>Item id:</strong> 7</div><div class="col-sm-4"><strong>Amount:</strong> 9.99<br><strong>Currency:</strong> EUR<br><strong>Shipping:</strong> 1<br><strong>Tax rate:</strong> 20</div></div>',
     'eps', '2023-02-08 12:00:00', 1);
$add(8, null, 'Where', 'location', 'GEO:51.5074,-0.1278;',
     '<strong>Latitude:</strong> 51.5074<br><strong>Longitude:</strong> -0.1278', 'png', '2023-02-09 12:00:00', 1);

$sql = "-- Generated by gen_fixture.php (prefix qr_). Load after php_schema.sql.\n";
$json = ['users' => [], 'dynamic' => [], 'statics' => []];
foreach ($users as [$id, $name, $pw, $type]) {
    $hash = password_hash($pw, PASSWORD_DEFAULT);
    $sql .= "INSERT INTO qr_users (id, username, password, type) VALUES ($id, " . q($name) . ", " . q($hash) . ", " . q($type) . ");\n";
    $json['users'][] = ['id' => $id, 'username' => $name, 'password' => $hash, 'user_type' => $type, 'plain' => $pw];
}
foreach ($dynamic as [$id, $owner, $name, $ident, $link, $fmt, $state, $scan, $created, $updated, $by]) {
    $fn = enc($name); $lk = enc($link);
    $sql .= "INSERT INTO qr_dynamic_qrcodes (id, id_owner, filename, identifier, link, qrcode, format, state, scan, created_at, updated_at, created_by) VALUES ($id, " . q($owner) . ", " . q($fn) . ", " . q($ident) . ", " . q($lk) . ", " . q("$fn.$fmt") . ", " . q($fmt) . ", " . q($state) . ", $scan, " . q($created) . ", " . q($updated) . ", " . q($by) . ");\n";
    $json['dynamic'][] = ['id' => $id, 'id_owner' => $owner, 'filename' => $fn, 'identifier' => $ident, 'link' => $lk, 'format' => $fmt, 'state' => $state, 'scan' => $scan, 'created_at' => $created, 'updated_at' => $updated, 'created_by' => $by,
                          'decoded_filename' => $name, 'decoded_link' => $link];
}
foreach ($statics as [$id, $owner, $name, $type, $sData, $sContent, $fmt, $created, $by]) {
    $fn = enc($name); $ct = enc($sContent);
    $sql .= "INSERT INTO qr_static_qrcodes (id, id_owner, filename, type, content, qrcode, format, created_at, updated_at, created_by) VALUES ($id, " . q($owner) . ", " . q($fn) . ", " . q($type) . ", " . q($ct) . ", " . q("$fn.$fmt") . ", " . q($fmt) . ", " . q($created) . ", " . q($created) . ", " . q($by) . ");\n";
    $json['statics'][] = ['id' => $id, 'id_owner' => $owner, 'filename' => $fn, 'kind' => $type, 'content' => $ct, 'format' => $fmt, 'created_at' => $created, 'updated_at' => $created, 'created_by' => $by,
                          'decoded_filename' => $name, 'expected_payload' => $sData];
}
file_put_contents(__DIR__ . '/php_fixture.sql', $sql);
file_put_contents(__DIR__ . '/php_fixture.json', json_encode($json, JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES) . "\n");
echo "ok\n";
