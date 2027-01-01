<?php
/**
 * KiraX OS 后台（单文件）
 * ------------------------------------------------------------------
 * 职责：登录后编辑 data.json。index.html 直接读取 data.json，
 *       保存即生效，不需要重新构建或上传静态页面。
 *
 * 首次访问会让你设置口令，口令以 password_hash 写入
 * kirax_admin_hash.php（该文件由服务器在首次设置时生成，不在发布包里）。
 */

session_start();

define('DATA_FILE', __DIR__ . '/data.json');
define('BACKUP_FILE', __DIR__ . '/data.json.bak');
define('HASH_FILE', __DIR__ . '/kirax_admin_hash.php');
define('MIN_PASS_LEN', 8);

/**
 * 默认口令的 bcrypt 哈希（口令：zhang0605）
 * 想改口令，用 PHP 生成新哈希后替换本串，或在服务器上放 kirax_admin_hash.php
 * 返回新哈希即可覆盖本默认值。
 */
define('DEFAULT_HASH', '$2y$12$lbg8lERq6S7wZSg6Xb1CEOjLEHcmZLsTLfcGVY1IXBhJu6/5m9Mcu');

function h($s)
{
    return htmlspecialchars((string) $s, ENT_QUOTES, 'UTF-8');
}

function admin_hash()
{
    if (is_file(HASH_FILE)) {
        $v = include HASH_FILE;
        if (is_string($v) && strlen($v) > 20) {
            return $v;
        }
    }
    return DEFAULT_HASH !== '' ? DEFAULT_HASH : null;
}

function read_data()
{
    if (!is_file(DATA_FILE)) {
        return array('__error' => '未找到 data.json，请把它和 index.html 放在同一目录');
    }
    $raw = @file_get_contents(DATA_FILE);
    if ($raw === false) {
        return array('__error' => 'data.json 读取失败，请检查文件权限');
    }
    $data = json_decode($raw, true);
    if (!is_array($data)) {
        return array('__error' => 'data.json 不是合法 JSON：' . json_last_error_msg());
    }
    return $data;
}

function write_data($data)
{
    $raw = json_encode($data, JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_PRETTY_PRINT);
    if ($raw === false) {
        return false;
    }
    if (is_file(DATA_FILE)) {
        @copy(DATA_FILE, BACKUP_FILE);
    }
    $tmp = DATA_FILE . '.tmp';
    if (@file_put_contents($tmp, $raw, LOCK_EX) === false) {
        return false;
    }
    return @rename($tmp, DATA_FILE);
}

function csrf()
{
    if (empty($_SESSION['csrf'])) {
        $_SESSION['csrf'] = bin2hex(random_bytes(16));
    }
    return $_SESSION['csrf'];
}

function csrf_ok()
{
    return isset($_POST['csrf']) && hash_equals(csrf(), (string) $_POST['csrf']);
}

/** 多行文本 -> 记录数组；每行用 | 分隔字段 */
function lines_to_rows($text, $min)
{
    $rows = array();
    $lines = preg_split('/\r\n|\r|\n/', (string) $text);
    foreach ($lines as $line) {
        $line = trim($line);
        if ($line === '') {
            continue;
        }
        $cells = array_map('trim', explode('|', $line));
        while (count($cells) < $min) {
            $cells[] = '';
        }
        $rows[] = $cells;
    }
    return $rows;
}

/** 记录数组 -> 多行文本 */
function rows_to_lines($rows, $keys)
{
    if (!is_array($rows)) {
        return '';
    }
    $out = array();
    foreach ($rows as $row) {
        if (!is_array($row)) {
            continue;
        }
        $cells = array();
        foreach ($keys as $k) {
            $cells[] = isset($row[$k]) ? (string) $row[$k] : '';
        }
        $out[] = implode(' | ', $cells);
    }
    return implode("\n", $out);
}

$notice = '';
$error = '';
$hash = admin_hash();
$authed = !empty($_SESSION['auth']);

/* 退出 */
if (isset($_GET['logout'])) {
    $_SESSION = array();
    session_destroy();
    header('Location: admin.php');
    exit;
}

/* 首次设置口令 */
if ($hash === null && isset($_POST['do_setup'])) {
    $p1 = isset($_POST['password']) ? (string) $_POST['password'] : '';
    $p2 = isset($_POST['password2']) ? (string) $_POST['password2'] : '';
    if (strlen($p1) < MIN_PASS_LEN) {
        $error = '口令至少 ' . MIN_PASS_LEN . ' 位';
    } elseif ($p1 !== $p2) {
        $error = '两次输入不一致';
    } elseif (!csrf_ok()) {
        $error = '会话已过期，请重试';
    } else {
        $newHash = password_hash($p1, PASSWORD_DEFAULT);
        $body = "<?php\n// 由后台首次设置时生成，删除本文件可重新设置口令\nreturn " . var_export($newHash, true) . ";\n";
        if (@file_put_contents(HASH_FILE, $body, LOCK_EX) === false) {
            $error = '无法写入 kirax_admin_hash.php，请给站点目录写权限（或先手动创建该文件）';
        } else {
            $_SESSION['auth'] = true;
            session_regenerate_id(true);
            header('Location: admin.php');
            exit;
        }
    }
}

/* 登录 */
if ($hash !== null && isset($_POST['do_login'])) {
    $pass = isset($_POST['password']) ? (string) $_POST['password'] : '';
    if (password_verify($pass, $hash)) {
        $_SESSION['auth'] = true;
        session_regenerate_id(true);
        header('Location: admin.php');
        exit;
    }
    sleep(1);
    $error = '口令不正确';
}

/* 保存内容 */
$data = read_data();
$writable = is_array($data) && !isset($data['__error']);

if ($authed && isset($_POST['do_save'])) {
    if (!csrf_ok()) {
        $error = '会话已过期，请重新提交';
    } elseif (!$writable) {
        $error = '当前状态不可写：' . (isset($data['__error']) ? $data['__error'] : '数据异常');
    } else {
        $site = isset($data['site']) && is_array($data['site']) ? $data['site'] : array();
        foreach (array('tagline', 'summary', 'version', 'build', 'commit', 'repository', 'license_note') as $k) {
            $site[$k] = isset($_POST[$k]) ? trim((string) $_POST[$k]) : '';
        }
        $data['site'] = $site;

        $metrics = array();
        foreach (lines_to_rows(isset($_POST['metrics']) ? $_POST['metrics'] : '', 4) as $r) {
            $metrics[] = array(
                'value' => (int) $r[0],
                'unit' => $r[1],
                'label' => $r[2],
                'note' => $r[3],
            );
        }
        $data['metrics'] = $metrics;

        $pillars = array();
        foreach (lines_to_rows(isset($_POST['pillars']) ? $_POST['pillars'] : '', 5) as $r) {
            $points = array();
            foreach (explode(';', $r[4]) as $pt) {
                $pt = trim($pt);
                if ($pt !== '') {
                    $points[] = $pt;
                }
            }
            $pillars[] = array('index' => $r[0], 'title' => $r[1], 'subtitle' => $r[2], 'body' => $r[3], 'points' => $points);
        }
        $data['pillars'] = $pillars;

        $logs = array();
        foreach (lines_to_rows(isset($_POST['changelog']) ? $_POST['changelog'] : '', 5) as $r) {
            $logs[] = array('date' => $r[0], 'version' => $r[1], 'commit' => $r[2], 'title' => $r[3], 'body' => $r[4]);
        }
        $data['changelog'] = $logs;

        $plan = array();
        foreach (lines_to_rows(isset($_POST['roadmap']) ? $_POST['roadmap'] : '', 3) as $r) {
            $plan[] = array('stage' => $r[0], 'title' => $r[1], 'body' => $r[2]);
        }
        $data['roadmap'] = $plan;

        $dls = array();
        foreach (lines_to_rows(isset($_POST['downloads']) ? $_POST['downloads'] : '', 4) as $r) {
            $dls[] = array('name' => $r[0], 'meta' => $r[1], 'desc' => $r[2], 'href' => $r[3]);
        }
        $data['downloads'] = $dls;

        if (write_data($data)) {
            $notice = '已保存并发布，前台刷新即可看到新内容';
        } else {
            $error = '写入失败，请确认 data.json 与站点目录可写';
        }
    }
}

$site = $writable && isset($data['site']) && is_array($data['site']) ? $data['site'] : array();
$metricsText = $writable ? rows_to_lines(isset($data['metrics']) ? $data['metrics'] : array(), array('value', 'unit', 'label', 'note')) : '';
$logText = $writable ? rows_to_lines(isset($data['changelog']) ? $data['changelog'] : array(), array('date', 'version', 'commit', 'title', 'body')) : '';
$planText = $writable ? rows_to_lines(isset($data['roadmap']) ? $data['roadmap'] : array(), array('stage', 'title', 'body')) : '';
$dlText = $writable ? rows_to_lines(isset($data['downloads']) ? $data['downloads'] : array(), array('name', 'meta', 'desc', 'href')) : '';
$pillarsText = '';
if ($writable && isset($data['pillars']) && is_array($data['pillars'])) {
    $lines = array();
    foreach ($data['pillars'] as $p) {
        $points = isset($p['points']) && is_array($p['points']) ? implode(';', $p['points']) : '';
        $lines[] = implode(' | ', array(
            isset($p['index']) ? $p['index'] : '',
            isset($p['title']) ? $p['title'] : '',
            isset($p['subtitle']) ? $p['subtitle'] : '',
            isset($p['body']) ? $p['body'] : '',
            $points,
        ));
    }
    $pillarsText = implode("\n", $lines);
}
$savedAt = is_file(DATA_FILE) ? date('Y-m-d H:i', (int) filemtime(DATA_FILE)) : '—';
?>
<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex, nofollow">
<title>KiraX OS — 后台</title>
<style>
  :root{
    --paper:#0b0b0c;--panel:#101012;--ink:#e9e5dd;--muted:#8b8880;--faint:#5d5b56;
    --line:rgba(233,229,221,.13);--line-strong:rgba(233,229,221,.26);--brass:#c8a45c;
    --mono:"SFMono-Regular",Menlo,Consolas,"Liberation Mono",monospace;
    --sans:-apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;
  }
  *{box-sizing:border-box}
  body{margin:0;background:var(--paper);color:var(--ink);font-family:var(--sans);font-size:15px;line-height:1.7}
  a{color:inherit;text-decoration:none}
  .top{display:flex;align-items:center;justify-content:space-between;padding:15px 28px;border-bottom:1px solid var(--line);position:sticky;top:0;background:rgba(11,11,12,.93);backdrop-filter:blur(12px);z-index:5}
  .brand{font-family:var(--mono);font-size:12px;letter-spacing:.26em}
  .brand b{color:var(--brass);font-weight:400}
  .meta{font-family:var(--mono);font-size:11px;letter-spacing:.1em;color:var(--faint);display:flex;gap:18px;align-items:center;flex-wrap:wrap}
  .meta a:hover{color:var(--brass)}
  .shell{max-width:1120px;margin:0 auto;padding:34px 28px 96px}
  .login{max-width:440px;margin:11vh auto;border:1px solid var(--line);background:var(--panel);padding:36px}
  .login h1{font-family:var(--mono);font-size:12px;letter-spacing:.26em;color:var(--muted);font-weight:400;margin:0 0 10px}
  .login p.t{font-size:25px;letter-spacing:-.01em;margin:0 0 12px}
  .login p.d{color:var(--muted);font-size:13.5px;margin:0 0 24px}
  .login label{display:block;font-family:var(--mono);font-size:10px;letter-spacing:.2em;color:var(--faint);margin:16px 0 8px}
  .login input[type=password]{width:100%;padding:12px 14px;background:#0b0b0c;border:1px solid var(--line-strong);color:var(--ink);font-family:var(--mono);font-size:14px;letter-spacing:.06em}
  .login input:focus{outline:none;border-color:var(--brass)}
  .btn{display:inline-block;font-family:var(--mono);font-size:11px;letter-spacing:.16em;padding:12px 22px;border:1px solid var(--line-strong);background:transparent;color:var(--ink);cursor:pointer;transition:background .3s,color .3s,border-color .3s}
  .btn:hover{background:var(--ink);color:var(--paper);border-color:var(--ink)}
  .btn.primary{border-color:var(--brass);color:var(--brass)}
  .btn.primary:hover{background:var(--brass);color:#0b0b0c}
  .msg{border-left:2px solid var(--brass);padding:10px 14px;margin:0 0 22px;font-size:14px;background:rgba(200,164,92,.06)}
  .msg.bad{border-color:#c96a5a;background:rgba(201,106,90,.07)}
  .head{display:flex;align-items:flex-end;justify-content:space-between;gap:20px;margin-bottom:28px}
  .head h1{font-size:30px;letter-spacing:-.02em;margin:0 0 4px;font-weight:500}
  .head .sub{color:var(--muted);font-size:13.5px}
  fieldset{border:1px solid var(--line);margin:0 0 22px;padding:22px 24px 26px;background:var(--panel)}
  legend{font-family:var(--mono);font-size:10px;letter-spacing:.24em;color:var(--brass);padding:0 8px;margin-left:-6px}
  .row3{display:grid;grid-template-columns:repeat(3,1fr);gap:18px}
  .row2{display:grid;grid-template-columns:1fr 1fr;gap:18px}
  label{display:block;font-family:var(--mono);font-size:10px;letter-spacing:.18em;color:var(--faint);margin:16px 0 7px}
  input[type=text],input[type=url],textarea{width:100%;background:#0b0b0c;border:1px solid var(--line);color:var(--ink);padding:11px 13px;font-size:14px;line-height:1.7;font-family:var(--sans)}
  textarea{font-family:var(--mono);font-size:12.5px;line-height:1.95;min-height:130px;resize:vertical;white-space:pre}
  input:focus,textarea:focus{outline:none;border-color:var(--brass);background:#0d0d0f}
  .hint{font-family:var(--mono);font-size:10.5px;color:var(--faint);margin:9px 0 0;line-height:1.9}
  .bar{position:sticky;bottom:0;padding:16px 0;background:linear-gradient(180deg,rgba(11,11,12,0),rgba(11,11,12,.97) 45%);display:flex;align-items:center;justify-content:space-between;gap:16px}
  .bar .st{font-family:var(--mono);font-size:10.5px;letter-spacing:.08em;color:var(--faint)}
  @media (max-width:760px){.row2,.row3{grid-template-columns:1fr}.head{flex-direction:column;align-items:flex-start}}
</style>
</head>
<body>

<div class="top">
  <div class="brand">KIRAX <b>ADMIN</b></div>
  <div class="meta">
    <span>数据源 data.json</span>
    <span>上次保存 <?= h($savedAt) ?></span>
    <?php if ($authed) { ?>
      <a href="index.html" target="_blank" rel="noopener">查看站点 &#8599;</a>
      <a href="admin.php?logout=1">退出</a>
    <?php } ?>
  </div>
</div>

<div class="shell">
<?php if (!$authed) { ?>

  <?php if ($hash === null) { ?>

    <div class="login">
      <h1>KIRAX OS 后台</h1>
      <p class="t">设置后台口令</p>
      <p class="d">这是首次访问。口令只以哈希形式保存在服务器上的 kirax_admin_hash.php，不会写入页面。</p>
      <?php if ($error !== '') { ?><div class="msg bad"><?= h($error) ?></div><?php } ?>
      <form method="post">
        <input type="hidden" name="csrf" value="<?= h(csrf()) ?>">
        <label for="p1">口令（至少 <?= MIN_PASS_LEN ?> 位）</label>
        <input id="p1" type="password" name="password" autocomplete="new-password" autofocus>
        <label for="p2">再输一次</label>
        <input id="p2" type="password" name="password2" autocomplete="new-password">
        <div style="margin-top:24px"><button class="btn primary" type="submit" name="do_setup" value="1">设置并进入</button></div>
      </form>
    </div>

  <?php } else { ?>

    <div class="login">
      <h1>KIRAX OS 后台</h1>
      <p class="t">输入口令继续</p>
      <?php if ($error !== '') { ?><div class="msg bad"><?= h($error) ?></div><?php } ?>
      <form method="post">
        <label for="p">口令</label>
        <input id="p" type="password" name="password" autocomplete="current-password" autofocus>
        <div style="margin-top:24px"><button class="btn primary" type="submit" name="do_login" value="1">进入后台</button></div>
      </form>
    </div>

  <?php } ?>

<?php } else { ?>

  <div class="head">
    <div>
      <h1>站点内容</h1>
      <div class="sub">保存后写回 data.json，前台刷新即生效，无需重新上传页面。</div>
    </div>
    <a class="btn" href="index.html" target="_blank" rel="noopener">预览站点</a>
  </div>

  <?php if ($notice !== '') { ?><div class="msg"><?= h($notice) ?></div><?php } ?>
  <?php if ($error !== '') { ?><div class="msg bad"><?= h($error) ?></div><?php } ?>
  <?php if (!$writable) { ?><div class="msg bad"><?= h(isset($data['__error']) ? $data['__error'] : '数据读取失败') ?></div><?php } ?>

  <form method="post">
    <input type="hidden" name="csrf" value="<?= h(csrf()) ?>">

    <fieldset>
      <legend>站点基础</legend>
      <div class="row3">
        <div>
          <label>版本号</label>
          <input type="text" name="version" value="<?= h(isset($site['version']) ? $site['version'] : '') ?>">
        </div>
        <div>
          <label>构建日期</label>
          <input type="text" name="build" value="<?= h(isset($site['build']) ? $site['build'] : '') ?>">
        </div>
        <div>
          <label>提交号</label>
          <input type="text" name="commit" value="<?= h(isset($site['commit']) ? $site['commit'] : '') ?>">
        </div>
      </div>
      <label>一句话定位</label>
      <input type="text" name="tagline" value="<?= h(isset($site['tagline']) ? $site['tagline'] : '') ?>">
      <label>站点说明</label>
      <textarea name="summary" style="min-height:96px;font-family:var(--sans);font-size:14px"><?= h(isset($site['summary']) ? $site['summary'] : '') ?></textarea>
      <div class="row2">
        <div>
          <label>仓库地址</label>
          <input type="url" name="repository" value="<?= h(isset($site['repository']) ? $site['repository'] : '') ?>">
        </div>
        <div>
          <label>页脚声明</label>
          <input type="text" name="license_note" value="<?= h(isset($site['license_note']) ? $site['license_note'] : '') ?>">
        </div>
      </div>
    </fieldset>

    <fieldset>
      <legend>指标 / 每行一条</legend>
      <textarea name="metrics"><?= h($metricsText) ?></textarea>
      <p class="hint">格式：数值 | 单位 | 说明 | 备注。数值只写数字，例：257909 | 条 | Studio APK 指令全量解码 | 0 条未实现 opcode</p>
    </fieldset>

    <fieldset>
      <legend>三层自研 / 每行一条</legend>
      <textarea name="pillars" style="min-height:190px"><?= h($pillarsText) ?></textarea>
      <p class="hint">格式：序号 | 标题 | 副标题 | 正文 | 要点（多条要点用分号分隔）</p>
    </fieldset>

    <fieldset>
      <legend>版本记录 / 每行一条，最新的放最上面</legend>
      <textarea name="changelog" style="min-height:240px"><?= h($logText) ?></textarea>
      <p class="hint">格式：日期 | 版本 | 提交号 | 标题 | 说明</p>
    </fieldset>

    <fieldset>
      <legend>路线图 / 每行一条</legend>
      <textarea name="roadmap"><?= h($planText) ?></textarea>
      <p class="hint">格式：阶段 | 标题 | 说明。阶段写「进行中」或「计划」，进行中会高亮。</p>
    </fieldset>

    <fieldset>
      <legend>获取方式 / 每行一条</legend>
      <textarea name="downloads"><?= h($dlText) ?></textarea>
      <p class="hint">格式：名称 | 元信息 | 描述 | 链接</p>
    </fieldset>

    <div class="bar">
      <div class="st">保存写入 data.json，并自动保留一份 data.json.bak</div>
      <button class="btn primary" type="submit" name="do_save" value="1">保存并发布</button>
    </div>
  </form>

<?php } ?>
</div>
</body>
</html>
