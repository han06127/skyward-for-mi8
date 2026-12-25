# Skyward for MI 8（小米8 dipper）

Skyward 是一个用 Rust 从零写的 Android recovery（上游：[kirklin/skyward](https://github.com/kirklin/skyward)）。本仓库是它的 **小米8（dipper）移植分支**。

> dipper 迭代树源码来自酷安 **@会搞机的小孩**（v1.0.2 源码）；上游作者 Kirk Lin。本分支由 han06127（酷安 芜湖0612）维护。

> **非官方移植分支构建**，不是 Skyward 官方发布；已知问题见下文。

> 当前预发布 **v1.3.1-pre**（基于上游 0.6.1，小米8 震动支持）；变更、验证和已知限制见 [RELEASE_NOTES_v1.3.1-pre.md](RELEASE_NOTES_v1.3.1-pre.md)。上一正式版仍可下载：[v1.3.0](https://github.com/han06127/skyward-for-mi8/releases/tag/skyward-0.6.1-v1.3.0)。

## 下载

最新预发布镜像（64MB，v1.3.1-pre，基于上游 0.6.1）：[skyward-dipper-v1.3.1-pre-73a9f43d.img](https://github.com/han06127/skyward-for-mi8/releases/download/skyward-0.6.1-v1.3.1-pre/skyward-dipper-v1.3.1-pre-73a9f43d.img)

sha256：`73a9f43d40d1050411f24ac607974d63d3a44aef273cb21617f3098506b70a3d`

上一正式版 v1.3.0：[skyward-dipper-v1.3.0-110d47a3.img](https://github.com/han06127/skyward-for-mi8/releases/download/skyward-0.6.1-v1.3.0/skyward-dipper-v1.3.0-110d47a3.img)

sha256：`110d47a352285a97ea583ac698237b300ae292ddb0a6a764c439e37756b9531d`

## 刷入

有电脑（fastboot）：

```
fastboot flash recovery skyward-dipper-v1.3.1-pre-73a9f43d.img
```

已 root 的系统里（MT 终端等）：

```
su
dd if=/sdcard/skyward-dipper-v1.3.1-pre-73a9f43d.img of=/dev/block/by-name/recovery bs=1M
sync; reboot recovery
```

（小米8 的 recovery 分区链接是 `/dev/block/by-name/recovery -> /dev/block/sda19`）

## 与官方版的差异 / 已知限制

- **单槽（A-only）**：没有 A/B 槽位切换，也没有双系统
- **不支持 WLAN**（A10 的 supplicant 是 HIDL）
- 没有 Skyward 更新 / OTA 相关功能
- 集成浏览器 / AERA 插件这类扩展不在本分支范围内
- **MTP USB 枚举**：v1.2.0-pre 及以前，切到 `mtp,adb` 时偶发让 UDC 停在 `not attached`。v1.3.0 改用内核 `mtp.gs0` + TWRP MTP 服务，已不再使用 FunctionFS MTP；详见 Release Notes。
- 刷机有风险，请先用其他 recovery 做完整备份。

## 上游 0.6.1 带来的改动

- 输入框支持点按/滑动定位光标，可在任意位置输入和删除（`typing.rs` 等）
- 擦除/恢复出厂设置页面：可选保留内部存储、只保留 Skyward 备份或全部不保留；擦除前显示“将清除/将保留”清单和各部分占用

## 本分支的修复

- 未加密 data 备份：`/data/unencrypted/ref` 不存在时不再报错
- pax 写入跳过值含换行的 xattr（修恢复时 `malformed pax extension`）
- 恢复时容忍旧备份里坏掉的 pax 记录
- wipe/unlock 容忍 ENOTTY（4.9 内核、未加密 data）
- **A-only 刷镜像**：无 A/B 槽位的机型，从内部存储安装 img 不再报 `not an A/B phone`
- session keyring 修复（KEY_SPEC_SESSION_KEYRING 改为 -3，启动线程前创建）
- MTP：加密目录改名/删除事件重读
- static_mount：解锁后 `/data` 不再被 `userdata` 覆盖
- **脚本安装 zip**：把原厂 `/system/bin/unzip` 换成 Skyward 自带的流式实现，`unzip -p "$ZIP" ...` 的 305 快刷包可以直接安装（`replace_commands`，dipper 默认开启）
- **MTP/ADB**：端口被外部切走（`sys.usb.config/state` 不再是 `mtp,adb`）后自动停止并重新拉起；拔插后自动恢复、停止不再卡死
- **v1.3.0 MTP 重做**：改用内核 `mtp.gs0`，由 TWRP MTP 服务提供存储；支持 ADB+MTP、仅 ADB、仅 MTP、全关，支持 data 未解锁、擦除前收回存储、服务崩溃自动重启
- **v1.3.1-pre 震动支持**：为小米8 的 QPNP haptics LED（`/sys/class/leds/vibrator`）新增震动后端，触摸振动、振动强度和开关反馈可用；新增「滑动时震动」开关、滑动震动连续性滑条和调试用测试滑块；修复连续拖动时脉冲被中途截断导致的震动强弱不一
- 设置存 `/mnt/persist/skyward`（清 data/cache 不丢）；自动解密延迟 5 秒；恢复 data 时缺 `/data/user_de` 不再失败

## 源码与构建

- 源码就是本仓库的 `main`
- 推代码或点 Actions → Build 会编译出 dipper 的 recovery（artifact 里拿 img）
- 上游自带的 `Lint and test` 在这份合并树上还有未同步的测试夹具，会失败；**不影响 dipper 构建产物**

## 许可

AGPL-3.0-or-later，见 [LICENSE](LICENSE)。v1.3.0 开始在 recovery 里打包 TWRP MTP 运行库及配套用户态，第三方来源和许可证见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 和 `licenses/`。
