# gOpenStackChanEffect

スタックちゃん（M5Stack CoreS3、320×240）の画面で、揺らめく光の顔を **62fps** で動かすための、描画コード・Mac 用シミュレーター・設計書です。

![円の縁の光と揺らめく光](docs/images/face.gif)

- 描画は Rust（`no_std`、ヒープなし）。Mac と本体で同じコードが動きます
- 本体の実測で、全場面 62fps。60 秒 3,720 枚で、落とした枠は 0 でした。画面の部品は毎秒 70.1 回書き換わるので、描いた絵はすべて画面に出ます
- 光は声の大きさと場面（聞いている・考えている・終わった・取り消した）で変わります

> 実験の公開です。M5Stack の公式のものではありません。本体への書き込みは、下の注意を読み、ご自分の責任で行ってください。

## どう作ったか

見た目と光の大きさは、Mac のシミュレーターで直しては見ることを繰り返して決めました。速さは、本体に入れて測っては直すことを繰り返して上げました。その間、絵が崩れていないことを Mac で改良前の絵と比べて確かめています。くわしくは [進め方](specs/01_全体設計.md#進め方) にあります。

## 読むもの

| 場所 | 内容 |
|---|---|
| [`specs/`](specs/README.md) | 60fps を超えるまでの設計と実測。送信、描画、2 つの CPU、SIMD、メモリ、測定。ESP32-S3 の設計資料つき |
| [`LiquidGlass/`](LiquidGlass/README.md) | リキッドガラス効果の見え方と作り方。ESP32-S3 向けの実装例つき |

## シミュレーターを動かす（Mac）

Apple Silicon の Mac と Rust が要ります。

```bash
git clone https://github.com/GridJapan/gOpenStackChanEffect.git
cd gOpenStackChanEffect
cargo run --release -p stackchan-sim -- view --ring --fps 62
```

終了は、窓をクリックして esc です。別のディスプレイに出すときは `--display "ディスプレイの名前"` を付けます。見つからなければ、最初の画面に出ます。

![シミュレーターの画面](docs/images/simulator.png)

| 命令（`cargo run --release -p stackchan-sim -- <命令>`） | すること |
|---|---|
| `view --ring` | 揺らめく光と、円の縁の光を出す。C で縁の入り切り、M で場面、E で表情 |
| `view` | 縁なしで出し、60fps に収まる最大の光を探すループを回す |
| `--fps 62` | `view`・`shot`・`bench` などに付けると、目標の fps を変える（付けなければ `device.conf` の 60） |
| `loop --seconds 30` | 画面なしでループだけを回す |
| `bench` | 1 フレームの時間の見積もりを出す |
| `check` | 帯の分け方や仕事の順番を変えても絵が同じで、光の外が黒のままかを確かめる |
| `record <フォルダ> --ring` | 画面を mp4 に撮る（ffmpeg を使う） |
| `shot <ファイル.png> --ring` | 画面を画像に書き出す |

画面に出る時間は、`device.conf` の値からの見積もりです。

## 中身

| 場所 | 役割 |
|---|---|
| `core/` | 描画本体。中央の光 `light.rs`、円の縁 `ring.rs`、顔 `face.rs` |
| `sim/` | Mac 用のシミュレーター。時間の見積もり、探索ループ、本体の立体表示 |
| `device/` | 本体用。2 つの CPU の分担 `duo.rs`、60MHz の送信 `fast.rs` |
| `device.conf` | 本体の速さの値。見積もりに使う |

## 本体（CoreS3）で動かす

[esp-rs の手順](https://docs.espressif.com/projects/rust/book/)で、ESP32-S3（Xtensa）用の Rust を入れておきます。`本体.py` は [uv](https://docs.astral.sh/uv/) で esptool を呼びます。

**先に、本体の中身を丸ごと控えます。** 控えが無いと、書き込みも復元もできません。

```bash
mkdir -p 控え
uvx esptool --chip esp32s3 read-flash 0 0x1000000 控え/flash_16MB.bin
```

控えには Wi-Fi の設定などが入ります。人に渡したり、公開したりしないでください（`.gitignore` に入れてあります）。

```bash
cd device
. ~/export-esp.sh
cargo build --release
python3 本体.py 見る     # 区画と、書き込む先を表示するだけ
python3 本体.py 入れる   # 使っていない側の区画に入れて、起動先を切り替える
python3 本体.py 戻す     # 控えから元に戻す
```

- `入れる` は、使っていない側の区画（OTA）を上書きします。いま動いている公式ファームウェアは残ります
- 区画が 2 面ある 16MB の公式ファームウェアを前提にしています。先に `見る` で確かめてください
- 首のサーボ・音・無線は使いません。同時に使うと余裕が足りなくなることがあります。そのときは `device/src/main.rs` の `FPS` を 60 に下げてください
- 手元の個体では、台座を付けると I2C が通じず動きませんでした。測定はすべて台座なしです
- 動作を確かめた画面は ILI9342C です。60MHz の送信は手元の 1 台での結果なので、絵が崩れるときは `device/src/fast.rs` の `MHZ` を下げてください

## 参考にしたもの

- 円の縁の光は、[X に投稿された動画](https://x.com/Curingieul/status/2137473271629074592)の縁の見え方を参考に、コードは一から書きました
- 顔の寸法と動き、電源と画面の立ち上げ順は、M5Stack の公式ファームウェアと [M5GFX](https://github.com/m5stack/M5GFX) の値に合わせました

## ライセンス

MIT License。[LICENSE](LICENSE) を見てください。

スタックちゃん、M5Stack、Apple、Liquid Glass などの名前は、それぞれの権利者のものです。
