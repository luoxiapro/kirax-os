# kirax.space 官网部署说明

四个文件，全部放在站点根目录即可：

| 文件 | 作用 |
| --- | --- |
| `index.html` | 前台页面。纯静态，不依赖 PHP，任何主机都能跑 |
| `admin.php` | 后台。登录后编辑内容，保存写入 `data.json` |
| `data.json` | 内容数据。前台每次打开都会读取它，改完不用重新上传页面 |
| `README.md` | 本说明，可以不部署 |

## 一、部署

1. 用 FTP 或主机面板把前三个文件（`README.md` 可选择性上传）传到站点根目录，一般就是 `public_html/` 或 `wwwroot/`。
2. 给目录和 `data.json` 写权限：文件 `644`，目录 `755`。后台保存时会用到写权限。
3. 打开 `https://kirax.space/admin.php`，用默认口令 `zhang0605` 登录。要改口令：在服务器根目录放一个 `kirax_admin_hash.php`，内容为 `<?php return '<新哈希>';`（哈希用 PHP 的 `password_hash('新口令', PASSWORD_DEFAULT)` 生成），它会覆盖代码里的默认值。
4. 登录后改内容，点“保存并发布”，前台刷新即生效。代码里写的是 `zhang0605` 的 bcrypt 哈希，明文不入库、不进页面。

如果主机不支持 PHP，前台 `index.html` 仍然正常工作，只是后台无法使用；此时改 `data.json` 后重新上传即可。

## 二、内容结构

`data.json` 顶层字段：

- `site`：版本号、构建日期、提交号、一句话定位、站点说明、仓库地址、页脚声明
- `metrics`：数字条，字段 `value` `unit` `label` `note`
- `pillars`：三层自研，字段 `index` `title` `subtitle` `body` `points`
- `changelog`：版本记录，字段 `date` `version` `commit` `title` `body`
- `roadmap`：路线图，字段 `stage` `title` `body`
- `downloads`：获取方式，字段 `name` `meta` `desc` `href`

后台里这些数组用“每行一条、字段用 | 分隔”的方式编辑，保存时自动转回 JSON，并留一份 `data.json.bak` 兜底。

## 三、每次版本更新的同步规则

发版流程约定为三步，顺序不要颠倒：

1. 代码侧提交并推送仓库，记下提交号（例如 `c0b9f7d`）。
2. `data.json` 的 `site.version` `site.build` `site.commit` 改成新值，并在 `changelog` 数组最前面插入一条记录。
3. 上传新的 `data.json`（或在后台点保存）。

前台首页的版本号、终端演示上方的时间线、页脚的版本字样都从 `data.json` 读取，不会出现页面与数据不一致的情况。

## 四、可选加固

- 后台路径可以改成随机名（例如 `admin-8f2c.php`），改完记得同步 `index.html` 页脚里的后台链接。
- 在 `.htaccess` 里加 `data.json` 的缓存控制，避免 CDN 缓存导致更新延迟：
  ```
  <Files "data.json">
    Header set Cache-Control "no-store, must-revalidate"
  </Files>
  ```
- 口令哈希写在 `admin.php` 的 `DEFAULT_HASH` 常量里；在服务器放 `kirax_admin_hash.php`（`<?php return '<hash>';`）可覆盖它，删掉该文件又回到默认口令。

## 五、许可与内容边界

站点文案只描述本项目已实现的能力与真实可复核的数字，不宣称尚未完成的特性。页面不引入外部字体、外部脚本、统计代码，全部资源内联，断网也能正常显示。
