# Skyward for MI 8（小米8 dipper）

Skyward 是一个用 Rust 从零写的 Android recovery（上游：[kirklin/skyward](https://github.com/kirklin/skyward)）。本仓库是它的 **小米8（dipper）移植分支**。

> dipper 迭代树源码来自酷安 **@会搞机的小孩**（v1.0.2 源码）；技术支持 @Chan___、fynne；上游作者 Kirk Lin。本分支由 han06127 维护。

## 下载

最新镜像（64MB）：[skyward-dipper-v1.0.2merge-e8521a3.img](https://github.com/han06127/skyward-for-mi8/releases/download/skyward-0.6.0-v1.0.2/skyward-dipper-v1.0.2merge-e8521a3.img)

sha256：`59adb7a0f3232286478a65315a9ec1b3604406dc3b4831feeffecd4b585cf772`

## 刷入

有电脑（fastboot）：

```
fastboot flash recovery skyward-dipper-v1.0.2merge-e8521a3.img
```

已 root 的系统里（MT 终端等）：

```
su
dd if=/sdcard/skyward-dipper-v1.0.2merge-e8521a3.img of=/dev/block/by-name/recovery bs=1M
sync; reboot recovery
```

（小米8 的 recovery 分区链接是 `/dev/block/by-name/recovery -> /dev/block/sda19`）

## 与官方版的差异 / 已知限制

- **单槽（A-only）**：没有 A/B 槽位切换，也没有双系统
- **不支持 WLAN**（A10 的 supplicant 是 HIDL）
- 没有 Skyward 更新 / OTA 相关功能
- 集成浏览器 / AERA 插件这类扩展不在本分支范围内

## 本分支的修复

- 未加密 data 备份：`/data/unencrypted/ref` 不存在时不再报错
- pax 写入跳过值含换行的 xattr（修恢复时 `malformed pax extension`）
- 恢复时容忍旧备份里坏掉的 pax 记录
- wipe/unlock 容忍 ENOTTY（4.9 内核、未加密 data）
- **A-only 刷镜像**：无 A/B 槽位的机型，从内部存储安装 img 不再报 `not an A/B phone`
- session keyring 修复（KEY_SPEC_SESSION_KEYRING 改为 -3，启动线程前创建）
- MTP：加密目录改名/删除事件重读
- static_mount：解锁后 `/data` 不再被 `userdata` 覆盖

## 源码与构建

- 源码就是本仓库的 `main`
- 推代码或点 Actions → Build 会编译出 dipper 的 recovery（artifact 里拿 img）
- 上游自带的 `Lint and test` 在这份合并树上还有未同步的测试夹具，会失败；**不影响 dipper 构建产物**

## 许可

AGPL-3.0-or-later，见 [LICENSE](LICENSE)
