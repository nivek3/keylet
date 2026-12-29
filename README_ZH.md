# Keylet

**为 Ethereum 和 Solana 提供密钥的 macOS 本机工具。**

[English](README.md) · [Node.js API](node/README_ZH.md) · [Python API](python/README.md) · [签名配置](docs/signing.md) · [测试](docs/testing.md)

Keylet 将助记词保存在 macOS Keychain，通过 Touch ID 或 Mac 登录密码认证，再把派生密钥交给自己的 viem、ethers 或 Ed25519 代码使用。

项目包含原生 macOS App `Keylet.app`，以及 Node.js 和 Python SDK。SDK 需要密钥时，会在后台启动已签名的 App。

SDK 的 `getKeyPair()` 会把派生私钥返回给调用进程。请在进程内使用私钥，避免写入日志或持久化存储。[本地签名](#本地签名)使用独立密钥，只返回签名和公开信息。

**当前尚未发布。** 请按下文从源码构建 App 和 SDK，先使用无资金的测试钱包；项目尚未接受独立安全审计。

```ts
import { getKeyPair } from 'keylet';
import { Wallet } from 'ethers';

const { privateKey } = await getKeyPair({
  name: 'trading', // 先在 App 中创建或导入这个名称的钱包。
  curve: 'secp256k1',
  index: 2,       // m/44'/60'/0'/0/2
});

const wallet = new Wallet(privateKey);
console.log(wallet.address); // 不要输出私钥或整个 wallet 对象。
```

观看钱包创建、系统认证及 Node.js 和 Python SDK 演示（1 分 3 秒）。

https://github.com/user-attachments/assets/d39ebe3f-f02b-4129-9d93-ef6b408db76c

## 能做什么

- 创建、导入英文 BIP-39 助记词，支持可选附加口令。
- 使用私有 Keychain 访问组保存钱包，通过系统认证读取。
- 免密浏览钱包名称及缓存的 Ethereum / Solana 地址。创建、导入或同步钱包时会缓存 index 0–9 的地址。
- 在钱包详情的 **Derived accounts** 中，按 index 或完整派生路径复制 Ethereum / Solana 地址。复制前会用钱包 Keychain 条目中的指纹核对缓存。指纹缺失、不匹配或路径尚未缓存时，需要认证以重新派生地址并刷新缓存。
- 认证并明确操作后显示助记词或删除钱包。
- 通过 Node.js 和 Python API 返回 secp256k1 或 SLIP-0010 Ed25519 公私钥。
- 生成、派生或导入 Ed25519 和 secp256k1 私钥用于[本地签名](#本地签名)，支持限时免确认的签名会话。

适用于需要派生密钥的本机脚本和开发工具，助记词由 Keychain 保存，访问受 macOS 系统认证控制。

## 从源码开始

- **构建环境：** macOS 14+、通过 rustup 安装的 Rust（版本固定在 [`rust-toolchain.toml`](rust-toolchain.toml)，会自动安装）、Apple 命令行开发工具、Python 3、Node.js 22+，以及 [`node/package.json`](node/package.json) 指定版本的 pnpm。
- **App 签名：** 需要签名证书，以及授权 bundle ID 和私有 Keychain 访问组的 provisioning profile。本地开发可按[免费 Personal Team 配置说明](docs/signing.md#personal-team)准备。Developer ID 签名和公证需要发布方加入付费 Apple Developer Program；未来安装正式签名版本的用户无需自己的开发者账号。

npm 包不包含 macOS App。使用 SDK 前，需要分别构建 App 和 SDK。

1. 克隆仓库：

   ```sh
   git clone https://github.com/nivek3/keylet.git keylet
   cd keylet
   ```

2. 使用自己的签名身份、profile 和获授权的 bundle ID 构建：

   ```sh
   bash scripts/build-native.sh \
     'Apple Development: Your Name (TEAMID)' \
     '/absolute/path/App.provisionprofile' \
     'com.nivek3.keylet'
   open build/Keylet.app
   ```

   Node SDK 通过 macOS 自动查找 Bundle ID 为 `com.nivek3.keylet` 的 App，不提供路径覆盖参数。用于 SDK 的 App 必须使用此 ID，并由 profile 授权。已有钱包的 App 应保持原 Bundle ID 和 Keychain 组，避免失去钱包访问权限；使用其他 ID 的旧 App 与 SDK 查找的目标相互独立。

3. 点击 **Add wallet** 或 **+**，创建或导入名为 `trading` 的钱包。新建时点击 **Show** 立即备份并验证助记词，或点击 **Skip** 直接保存，稍后再备份。**Skip & save** 会跳过备份验证并保存钱包。导入时可选填已知的 Ethereum 地址或 Ed25519 公钥。填写后，只有与派生结果一致才能导入。在钱包详情打开 **Seed phrase**，经 macOS 认证后即可查看已保存的助记词。

4. 构建 SDK 并运行示例：

   ```sh
   pnpm --dir node install --frozen-lockfile --ignore-scripts
   pnpm --dir node run build
   cd node
   node --import tsx examples/ethers-v6.ts trading 2
   ```

   在本机完成认证，示例会输出 `index: 2` 的 Ethereum 地址。另有 [ethers v5](node/examples/ethers-v5.ts)、[viem](node/examples/viem.ts)、[Ed25519](node/examples/ed25519.ts) 示例。

正式发布后，在业务项目中运行 `npm install keylet` 即可安装 SDK，使用者无需自行编译。安装并打开完整 App，让 macOS 登记 `com.nivek3.keylet`，自动查找支持 App 改名。详见 [API 与故障排查](node/README_ZH.md)。

在 macOS 上运行 `python -m pip install keylet-py` 安装 Python SDK。详见 [Python 安装与 API 文档](python/README.md)。

## 工作方式

```mermaid
flowchart LR
    A[Node.js 业务脚本] --> B[原生桥接模块]
    B --> C[已签名 Keylet App]
    C --> D[系统认证]
    D --> E[macOS Keychain]
    E --> C
    C -->|派生公私钥| B
    B --> A
```

已签名 App 负责 Keychain 访问。SDK 需要密钥时会启动 App 的后台模式，无需一直打开钱包窗口。

### 密钥选择与 Ed25519

`curve` 必传。secp256k1 接受 `index`（默认 `0`）或完整 EVM `path`，两者不能同时传。Ed25519 必须显式指定仅含 hardened 派生的完整 `path`，不接受 `index`：

```ts
const keys = await getKeyPair({
  name: 'trading',
  curve: 'ed25519',
  path: "m/44'/501'/2'/0'",
});
```

硬化索引可以用单引号或小写 `h` 表示。例如，`m/44h/501h/2h/0h` 和 `m/44'/501'/2'/0'` 派生出同一把密钥。

结果均为带 `0x` 前缀的十六进制字符串。Ed25519 返回 32 字节子 seed 和 32 字节公钥，不是 64 字节 Solana keypair；应使用 Ed25519 工具，不能传给 ethers `Wallet` 来获得对应 Solana 账户。

恢复现有账户必须使用原派生路径和 BIP-39 附加口令。密钥格式、参数和示例详见 [Node.js API 文档](node/README_ZH.md)。

## 安全边界

**Keylet 保护密钥的存储，导出后的私钥由调用进程控制。** 删除钱包或锁屏都无法撤回或清除已导出的副本。不要记录或持久化私钥。

- 使用 `WhenUnlockedThisDeviceOnly`、用户在场认证和私有 Keychain 访问组。本机展示清单仅缓存名称与公开地址。
- Node 调用在当前进程内复用 macOS 认证上下文，不缓存密钥或失败结果。在 **… → Settings → Reuse Node auth** 中输入整数分钟并保存。App 将时长写入私有 Keychain 组，从认证成功起计时，连续调用不会续期。默认值为 `0`，每次调用都要认证。单次调用的 `authTTL` 限制见 [API 文档](node/README_ZH.md)。
- App 内显示助记词和删除钱包始终单独认证。助记词默认遮罩，显示 60 秒、失焦、离开页面或点击 Hide 后清除。
- 在 **Import wallet** 中，点击任意编号格后按 **⌘V** 可粘贴整段助记词，表格会自动按词数调整。也可以粘贴单个词替换当前格，手动输入时按空格跳到下一格。两个口令框同样支持 **⌘V**。点击 **Show** 核对助记词，点击 **Hide** 重新遮罩。60 秒后或窗口失焦时，助记词会自动隐藏。粘贴后剪贴板内容不变。
- 手动减少词数时，只有会清除已填内容才会要求确认。按 Esc 或切换窗口可取消，保留全部内容。整组粘贴仍可一次替换。返回钱包详情会清空助记词和两栏口令，同一次导入会保留 **No passphrase**（无口令）的选择。
- 显式复制的内容在应用运行期间 60 秒后、阻塞认证前或正常退出时清理，前提是剪贴板仍为本应用最后一次写入。无法撤回其他软件保留的副本。
- SDK 需要已登录的 macOS 会话完成交互认证，不面向浏览器、Linux/Windows 服务或无人值守任务。
- 保留独立离线备份。BIP-39 附加口令会改变钱包，它不是 Mac 登录密码。不要在 issue 或日志中发送秘密。

## 本地签名

已签名的 macOS App 可以把专用签名密钥存到私有 Keychain 组中的独立条目里。签名密钥（signer）与链无关：Ed25519 signer 用于 Solana，secp256k1 signer 用于 Ethereum 和 Bitcoin。CLI 只返回公钥和签名，不返回私钥。普通钱包的 `getKeyPair()` 和助记词界面无法读取 signer 条目。

```sh
keylet=./build/Keylet.app/Contents/MacOS/keylet
"$keylet" signer create sol                                # 随机 Ed25519 密钥（默认）
"$keylet" signer create evm --curve secp256k1              # 随机 secp256k1 密钥
"$keylet" signer derive btc --wallet trading --curve secp256k1 --path "m/84'/0'/0'/0/0"
"$keylet" signer public-key evm
"$keylet" signer sign sol < message.bin
```

`create` 在本机生成一把随机密钥，没有备份。`derive` 会认证一次以读取钱包，把 `--path` 对应的密钥复制到 signer 条目，之后不再读取助记词。这把密钥可以用助记词和路径恢复。删除钱包不会删除 signer。secp256k1 接受最多十级的任意 BIP-32 路径；Ed25519 只接受全 hardened 路径。

### 导入外部私钥

在 **New Signer → Import Key** 中填写名称，选择曲线，输入私钥或点 **Paste** 粘贴。请用已知的 Solana 地址或压缩公钥核对预览，确认后点 **Import Signer**。切换曲线或窗口失焦会清空输入框。粘贴后系统剪贴板内容不变。请独立保留原始密钥备份。

- **secp256k1** 支持 32 字节私钥，写成 64 位十六进制字符，可带 `0x` 前缀。
- **Ed25519** 支持相同十六进制格式的 32 字节种子，也支持 64 字节 Solana 密钥对的 Base58 字符串或 JSON 字节数组。后半段公钥必须与种子匹配。

CLI 必须指定 `--curve`，通过管道或文件重定向读取一份文本密钥，最多 4096 字节。CLI 拒绝直接从终端交互读取私钥。请避免让私钥出现在命令行参数或 shell 历史中。以下示例使用已有且受保护的测试文件。

```sh
"$keylet" signer import trading-evm --curve secp256k1 < /path/to/test-key.hex
"$keylet" signer import trading-sol --curve ed25519 < /path/to/test-keypair.json
"$keylet" signer sign trading-evm < digest32.bin
"$keylet" signer sign trading-sol < message.bin
```

导入会创建独立的 signer，不会覆盖同名条目。核对导入返回的公钥后，即可用同一个名称调用 `sign`、`session`、`signWithSigner()` 或 `sign_with_signer()`。

### 签名输入与输出

`sign` 从标准输入读取原始字节：

- **Ed25519**：1 至 1232 字节。签 Solana 交易时提供序列化的交易 **message**。返回 `publicKey`、Base58 `address` 和 64 字节 `signature`。
- **secp256k1**：恰好一个 32 字节 digest，例如 Ethereum 交易哈希、EIP-191 或 EIP-712 哈希，或 Bitcoin sighash。返回 33 字节压缩公钥 `publicKey`、64 字节 `signature`（`r || s`，low-S，RFC 6979）和 `recoveryId`（0 或 1）。由调用方编码，例如 Ethereum 的 `v = recoveryId + 27` 或 EIP-155，Bitcoin 的 DER 加 sighash 字节。不支持 Taproot（Schnorr）。

Keylet 不为 secp256k1 signer 生成链上地址，请由公钥自行计算。交易由调用方构造、编码和提交。

### 签名会话

`session` 保持一个进程常驻，每行处理一个请求，脚本可以连续签名而不必每次启动新进程：

```sh
"$keylet" signer session evm --ttl 300
{"payload":"0x<32 字节 digest 的 hex>"}
```

每行响应的字段与 `sign` 相同。任何错误都会结束会话。在 **… → Settings → Reuse signer auth** 中设置分钟数后，会话在认证成功后的这段时间内不再弹出确认。`--ttl` 只能缩短这个窗口。默认值为 `0`，每次签名都要认证。窗口从认证成功起计时，连续使用不会续期；修改设置后，已在运行的会话也会按新值执行。每个会话进程独立认证。

**Keylet 只做盲签。**它不解码签名内容，也不做额度、白名单、Swap 校验等交易策略，这些需要由调用方的服务实现。每次认证提示会显示 signer 名称、字节数；内容不超过 32 字节时直接显示内容本身，否则显示 SHA3-256 摘要。会话的第一次提示还会说明免确认窗口。窗口内，持有会话的进程可以签任意内容。请使用资金有限的专用 signer，并尽量缩短窗口。

[Node.js](node/README_ZH.md#使用本地签名密钥) 和 [Python](python/README.md#sign-with-a-local-signer) SDK 把签名会话封装为 `signWithSigner()` 和 `sign_with_signer()`，返回前会校验每个签名。

默认构建中的 signer 密钥绑定本机，仅用于签名。执行 `"$keylet" signer delete <名称>` 并认证会永久删除该密钥。

旧版 signer 验证失败并显示 **Unavailable** 时，可在详情页选择 **Review Legacy Signer…**。认证后，Keylet 会核对旧格式记录与本机缓存的公钥。请核对确认页上的名称和公钥。只有勾选确认、点击 **Delete** 并再次认证，才会永久删除同一条记录。缺少匹配的缓存、记录格式未知或条目已更换时，清理会停止。随机密钥可能只有这一份，请勿为了排查问题而删除。

**仅限启用私钥导出的 Keylet 开发版**。在已正确签名的开发包中，创建、派生或导入时勾选“Allow private key export”，或给 `signer create`、`signer derive` 或 `signer import` 添加 `--exportable yes`。已有条目无法改为可导出。用开发包的可执行文件运行 `signer export <名称>` 会打开核验窗口，终端不会输出私钥。显示和复制每次都要单独认证。显示最长 60 秒，复制后 30 秒尝试清除本次写入的内容。其他应用可能保留副本，请只用测试密钥。

## 开发与文档

[`crates/`](crates/) 包含 App、密钥派生、共享桥接和语言绑定。[`node/`](node/) 包含 TypeScript API 与示例。[`python/`](python/) 包含 Python 打包配置与测试。

- [Node.js API 与故障排查](node/README_ZH.md)
- [构建与签名](docs/signing.md)，包含 [macOS 手动发布 CI](docs/signing.md#manual-macos-release-ci)
- [测试与交互检查](docs/testing.md)
- [Node 打包与发布](node/README_ZH.md#开发与发布)

App 使用 Cargo 和脚本构建，Xcode 用于 Personal Team provisioning。

## 安全与反馈

报告问题时请提供 macOS 版本、CPU 架构、Node/Bun 版本、App/SDK 版本及错误码。复现只使用公开测试数据；安全问题请使用 [GitHub 私密漏洞报告](https://github.com/nivek3/keylet/security/advisories/new)。

## 许可证

[MIT](LICENSE)
