# Voice In for Mac

キーを押している間だけ話すと、整えた文章が今使っているアプリに入る、Mac 用の音声入力アプリです。

[voice-inn-linux](https://github.com/watawatan1984/voice-inn-linux)（Python 版）の動きをそのままに、Rust と macOS の標準部品だけで作り直しました。

| | Python 版 | この版 |
| --- | --- | --- |
| 待機中のメモリ | 73 MB | **11 MB** |
| 起動 | 1.3〜1.8 秒 | **0.2 秒** |
| キーを離したあと、アプリ自身が使う時間 | 0.3〜0.4 秒（入力先を見分ける最初の設定では1.4秒） | **0.05 秒** |
| ディスク | 683 MB と Python | **5.3 MB** |

同じ Mac（GitHub Actions の M1 仮想マシン）で測った値です。AI の返事を待つ時間は含みません。[測り方と詳しい結果](docs/MEASUREMENTS.md)

## 使い方

1. 入力したい場所にカーソルを置く。
2. **左 Option キー**を押したまま話す。
3. 離すと、文章が貼り付けられる。

画面の丸いボタンが今の状態です。ドラッグで動かせ、右クリックで設定と履歴を開けます。メニューバーの🎤からは AI の切り替えもできます。

| 色 | 状態 |
| --- | --- |
| 黒 | 待っている |
| 赤 | 録音中 |
| 黄 | 文字にしている |
| 緑 | 貼り付けた |
| 濃い赤 | 失敗（理由はボタンの横と履歴に出ます） |

## 入れ方

macOS 12 以降向けです（動作を確かめたのは 15、26、27）。ターミナルに貼り付けてください。Rust がまだなら、先に [rustup.rs](https://rustup.rs) の手順で入れます。

```bash
xcode-select --install          # 入っていれば不要
brew install cmake              # Mac の中だけで文字起こしするときだけ必要
git clone https://github.com/watawatan1984/voice_inn_mac.git
cd voice_inn_mac
scripts/build-app.sh --install
```

`/Applications/Voice In.app` ができて起動します。初回は設定ウィザードが開きます。

- `--no-local` を付けると、ローカル認識を外して小さく作ります。
- `--universal` を付けると、Intel の Mac でも動くアプリになります。

### Mac の許可

ウィザードの途中で3つの許可を求めます。あとからメニューバーの🎤でも開けます。

| システム設定の項目（プライバシーとセキュリティ） | 何のため |
| --- | --- |
| マイク | 録音 |
| 入力監視 | 録音キーを押したことを知る。文字キーは受け取りません |
| アクセシビリティ（macOS 27.3 以降は「システムとAppの保護の上書き」） | ⌘V を送って貼り付ける |

アクセシビリティを許可しなくても使えます。そのときは文章がクリップボードに入るので、自分で ⌘V を押します。

> **作り直したあとに反応しなくなったら**: macOS はアプリの署名ごとに許可を覚えるため、ビルドし直すと許可のやり直しが必要です。システム設定の一覧で Voice In を「−」で消してから、もう一度許可してください。自分の署名用証明書があれば `VOICEIN_SIGN_ID="証明書の名前" scripts/build-app.sh --install` で、更新後も許可が残ります。

## AI の選び方

| | 送り先 | 必要なもの |
| --- | --- | --- |
| Gemini | Google | [API キー](https://aistudio.google.com/apikey) |
| Groq | Groq | [API キー](https://console.groq.com/keys) |
| Local | どこにも送らない | モデルのダウンロード（最初の設定で約0.6GB） |

Local は録音のたびにモデルを読み込み、終わるとメモリを全部返します。最初の設定は `large-v3-turbo` で、認識している間だけ約1.2GBを使います。`small` にすると約0.7GBで済みますが、専門用語の聞き取りは落ちます。

## Python 版から移るとき

設定、APIキー、履歴は同じ場所（`~/.config/voice-in/` と `~/.local/state/voice-in/`）を使うので、そのまま引き継がれます。

元の版との対応と、変えたところ、直したところは [docs/PARITY.md](docs/PARITY.md) にあります。

## 開発

```bash
cargo test --workspace          # テスト
scripts/build-app.sh            # dist/Voice In.app を作る
```

- 設計と、次に足すアシストモードと Raycast 連携のための場所: [docs/DESIGN.md](docs/DESIGN.md)
- 測定の方法と結果: [docs/MEASUREMENTS.md](docs/MEASUREMENTS.md)
- `tests/mac/` は、使い捨ての Mac（GitHub Actions）で録音キーから貼り付けまでを通すテストです。許可の設定を書き換えるので、手元では動きません。

ログは `~/.local/state/voice-in/app.log` です。話した内容と API キーは書きません。

## ライセンス

MIT（元の版と同じ）
