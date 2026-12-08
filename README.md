# cp0-ime

CardputerZero の内蔵 1.9" LCD ターミナル（`UISTPage` / `M5CardputerZero-APPLaunch`）上で直接日本語入力を行うための、軽量・外部クレート依存ゼロの Rust 製 PTY 日本語入力フロントエンドプロセッサ（FEP）です。

## 概要・背景

CardputerZero は画面とキーボードの経路が 2 系統に分かれており、内蔵キーボード（`tca8418c`）の入力は Wayland デスクトップ（`labwc`）ではなくランチャー内蔵ターミナルに直接届きます。

- **内蔵 LCD ターミナルの制約に最適化**:
  - `UISTPage` は `JetBrainsMono-Bold.ttf` のフォールバックとして `AlibabaPuHuiTi-3-55-Regular.ttf` を参照しており、ひらがな・カタカナ・漢字の表示と全角幅（CJK）に対応しています。
  - 画面が 10 行表示（80×24 バッファのパン表示）のため、最下行にステータスバーを常駐させる方式ではなく、**カーソル位置にインラインで変換状態を表示する方式**（`CSI s` / `CSI u`）を採用しています。
  - `STKeyEncoder::encode` が `Ctrl+Space`（`\x00`）を破棄する仕様のため、日英切替には **`Ctrl+J`** を割り当てています。
- **軽量構成**:
  - 外部クレート依存なし（Rust 標準ライブラリ + POSIX FFI のみ）で、バイナリサイズは約 325 KB です。
  - 変換エンジンには CardputerZero（Debian 13 trixie）の `apt` で導入した `/usr/lib/aarch64-linux-gnu/libanthy.so.1` を `dlopen` で動的ロードして使用します（Anthy が見つからない環境でも、ひらがな・カタカナ入力のみフォールバック動作します）。

---

## 前提：CardputerZero への Anthy 導入手順

CardputerZero の初期イメージには Anthy（かな漢字変換エンジン・辞書）が入っていません。

- **AppStore（または `sudo apt install ./cp0-ime_0.1.4_arm64.deb`）から入れる場合**: パッケージの依存関係（`Depends: anthy, libanthy1t64 | libanthy1`）により、必要な Anthy パッケージも自動でインストールされます。
- **バイナリ単体を手動で配置する場合**: 事前に CardputerZero 上で以下のコマンドを実行して Anthy を導入してください。

```bash
sudo apt-get update
sudo apt-get install -y --no-install-recommends anthy libanthy1t64
```

> [!NOTE]
> - CardputerZero（RAM 512MB / Debian 13 trixie）では、不要な関連パッケージを増やさないため `--no-install-recommends` の指定をおすすめします。また、`libcamera` 等の更新によるカメラアプリの動作不良を避けるため、一括の `apt upgrade` は行わず新規パッケージ追加のみに留める運用が安全です。
> - 導入後、`/usr/lib/aarch64-linux-gnu/libanthy.so.1` が存在すれば kanji 変換が有効になります：
>   ```bash
>   ls -l /usr/lib/aarch64-linux-gnu/libanthy.so.1
>   ```

---

## 基本的な使い方

### 1. 内蔵 LCD ターミナルでの自動起動

`~/.bashrc` の設定により、内蔵 LCD ターミナル（`TERM=st-256color` かつ非 SSH・対話端末）を開くと自動で `cp0-ime` が起動します。

- **SSH 接続時**や **HDMI 接続時の `lxterminal`**（`uim-fep` 用）では起動せず、競合しません。

### 2. 手動起動

任意のコマンドをラップして起動することもできます。

```bash
# デフォルトシェル（bash）をラップして起動
cp0-ime

# 特定のコマンド（例: vim）上で日本語入力を有効にして起動
cp0-ime -- vim memo.txt
```

どこから起動しても、ホームディレクトリに移ってからシェル（または `--` のあとのコマンド）を始めます。`cp0-ime -- vim memo.txt` のような相対パスも、ホームディレクトリから見た位置になります。

### 3. 日本語入力の流れ

1. **`Ctrl + J`** を押すと日本語モード（ひらがな）が ON になり、カーソル位置に色付きの **`[あ]`** バッジ（入力待機状態の目印で、文字としては入力されません）が表示されます。
2. ローマ字を入力すると、下線付きで **`[にほんごにゅうりょく]`** のようにインライン表示されます。
3. **`Space`** を押すと Anthy によるかな漢字変換が始まり、選択中の文節が反転表示されます（複数候補がある場合は **`[日本語(1/5)入力]`** のように候補数も表示されます）。
4. **`Space`** または **`↓`** / **`Ctrl + N`** で次候補、**`↑`** / **`Ctrl + P`** で前候補を選びます。
5. 文節が複数ある場合は **`←`** / **`→`**（本体キーボードでは **`Fn+Z`** / **`Fn+C`** または **`Ctrl+B`** / **`Ctrl+F`**）で移動し、**`Tab`** / **`>`** / **`<`** で文節の長さを調整できます。
6. **`Enter`** で確定します（変換前に入力中のひらがな・カタカナをそのまま確定したい場合も **`Enter`**）。
7. 英数入力に戻すときは、もう一度 **`Ctrl + J`** を押します（`[あ]` バッジが消えて直接入力モードになります）。

---

## キー操作一覧

### モード切替

| キー | 動作 |
| --- | --- |
| `Ctrl + J` | 日本語入力 ON / OFF 切替（直接入力 ↔ `[あ]` / `[ア]`）。入力中・変換中に押した場合は確定してから直接入力へ戻ります |
| `Ctrl + K` | ひらがな（`[あ]`） / カタカナ（`[ア]`）切替（入力中の文字列も即座に変換されます） |

### 入力中（未変換状態 `[...]`）

| キー | 動作 |
| --- | --- |
| 英字・記号 | ローマ字入力 / 句読点入力 |
| `Space` | かな漢字変換を開始 |
| `Enter` | ひらがな（またはカタカナ）のまま確定 |
| `Backspace` | 1 文字削除（空になると入力待機 `[あ]` に戻る） |
| `Esc` / `Ctrl + G` | 未変換文字列をすべて取り消し |

### 変換中（候補選択状態 `[...]`）

| キー | 動作 |
| --- | --- |
| `Space` / `↓` / `Ctrl + N` | 次の変換候補へ |
| `↑` / `Ctrl + P` | 前の変換候補へ |
| `→` / `Ctrl + F`（または `Fn + C`） | 次の文節へ移動 |
| `←` / `Ctrl + B`（または `Fn + Z`） | 前の文節へ移動 |
| `Tab` / `>` | 選択中の文節を 1 文字伸ばす |
| `<` | 選択中の文節を 1 文字縮める |
| `Enter` | 変換結果を確定 |
| `Backspace` / `Esc` / `Ctrl + G` | 変換をキャンセルして未変換状態へ戻る |
| 英字・句読点 | 現在の変換を自動確定し、続けて新しい文字を入力 |

> [!TIP]
> CardputerZero 本体の方向キーは `Fn + E / S / Z / C` や `Fn + F / X` に対応していますが、アプリケーションによっては `Ctrl + N / P / F / B` を使う方が確実な場合があります。

### 画面のスクロール（内蔵ターミナルの操作）

画面から流れた行は、内蔵ターミナル（`UISTPage`）が履歴として残しています。次の操作は cp0-ime ではなく内蔵ターミナル自体の機能で、ターミナルのヘルプに書かれているものです（ランチャー 0.6.111 で確認）。

| キー | 動作 |
| --- | --- |
| `Shift + Fn + L` | 1 画面ぶん上へスクロール（Page Up） |
| `Shift + Fn + M` | 1 画面ぶん下へスクロール（Page Down） |
| `Fn + 6`（F6） | Viewport 表示（大きな画面を動かして見る表示）との切り替え |
| `Fn + 4 / 5 / 7 / 8`（F4 / F5 / F7 / F8） | Viewport 表示で見る位置を動かす |

---

## ローマ字・記号入力の仕様

- **句読点・記号**:
  - `,` → `、`
  - `.` → `。`
  - `-` → `ー`
  - `[` → `「`
  - `]` → `」`
  - `/` → `・`
- **促音（っ）**: `kitte`（きって）、`zasshi`（ざっし）のように子音を重ねて入力します（`xtu` / `ltu` / `xtsu` / `ltsu` も可）。
- **撥音（ん）**: `nn`、`n'`、または母音/`y`/`n` 以外の子音の前で自動的に `ん` になります（例: `nihongo` → `にほんご`、`konnnichiha` → `こんにちは`）。文末の単独 `n` は `Space`（変換）や `Enter`（確定）時に `ん` へ確定します。
- **小書き文字**: `xa`〜`xo` / `la`〜`lo`（ぁ〜ぉ）、`xya`〜`xyo` / `lya`〜`lyo`（ゃ〜ょ）、`xwa` / `lwa`（ゎ）。

---

## ビルドとデプロイ

macOS（Apple Silicon）上の ARM64 Docker コンテナ（`rust:1-bookworm`）でテスト・ビルドし、ADB 経由で実機へ配置できます。

```bash
# 1. ユニットテストとリリースビルド
docker run --rm --platform linux/arm64 \
  -v /Users/<username>/Dev/cp0-ime:/work -w /work rust:1-bookworm \
  bash -c "cargo test && cargo build --release"

# 2. 実機へバイナリを配置
adb push target/release/cp0-ime /usr/local/bin/cp0-ime
adb shell "chmod 755 /usr/local/bin/cp0-ime"
```

### `~/.bashrc` への自動起動設定

```bash
# cp0-ime (内蔵LCDターミナル UISTPage 用 日本語入力FEP: Ctrl+J で日英切替)
if [ "$TERM" = "st-256color" ] && [ -z "$CP0_IME_ACTIVE" ] && [ -z "$SSH_CONNECTION" ] && [ -t 0 ] && [ -t 1 ] && command -v cp0-ime >/dev/null 2>&1; then
    exec cp0-ime
fi
```

---

## トラブルシューティング・アンインストール

- **変換候補が出ずひらがなのままになる場合**:
  実機上に `libanthy.so.1` と `anthy` 辞書があるか確認してください。
  ```bash
  ls -l /usr/lib/aarch64-linux-gnu/libanthy.so.1
  ```
- **一時的に `cp0-ime` を使わずにシェルを起動したい場合**:
  ```bash
  CP0_IME_ACTIVE=1 bash
  ```
- **アンインストール**:
  1. `~/.bashrc` から `cp0-ime` のブロックを削除
  2. `sudo rm -f /usr/local/bin/cp0-ime`
