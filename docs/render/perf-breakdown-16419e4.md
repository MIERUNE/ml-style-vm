# 実スタイルの描画内訳と次の高速化候補（ml2drender 16419e4）

> 作業中のメモ。他のエージェントと分担するため、節ごとに「状態」と「担当/PR」を書く。追記は節の末尾へ。
> 計測パッチと再現手順: [`../measurements/render-breakdown-16419e4/`](../measurements/render-breakdown-16419e4/README.md)。
> 近い計測: [`../measurements/bright-layers-16419e4/`](../measurements/bright-layers-16419e4/README.md)（別セッション、同じ条件で数値もほぼ一致）。

## 状態一覧（随時更新）

| 候補 | 状態 | PR / 担当 |
|---|---|---|
| A. 塗りの縁取り（fill-antialias）を減らす | 見送り（効果 ~0.1 ms） | — |
| B. 描画後に残るメモリ（`BucketFeature` ほか） | マージ済み（f570e1b）。CI の WASM XYZ ピーク bright 26.9→24.3 MiB、basic 12.4→10.3 MiB | ml2drender #145 |
| C. `merge_lines` の文字列キー廃止 | #151 に取り込まれてマージ済み（#143 は閉じた） | ml2drender #151 |
| D. ベンチに `Open Sans Regular` / `Italic` がない | マージ済み | ml2drender #146 |
| E. ラベル整形・描画（フォント補完時） | 内訳まで。WASM で描画の 18%（z15） | — |
| F. WASM の内訳（名前付き WASM の CPU プロファイル） | 計測済み | — |
| G. earcut | 見送り（初回のみ、偏りなし） | — |
| H. アロケータ交換 | 既に却下済み（[infrastructure-and-extra-perf.md](infrastructure-and-extra-perf.md) の talc） | — |
| J. `filtered_features` の配列の伸長と名前検索 | 閉じた（効果 ~1.5% でベンチの雑音以内。AGENTS.md の方針） | ml2drender #149（closed） |
| K. bench の単一ビューを「温まったレンダラ＋新しいタイル」で測る | マージ済み | ml2drender #153 |
| I. bench の全体ピークメモリ（34.6 MiB）を決めるケース | 特定済み: `GeoJSON 10k labels` | 関連 PR #137 |
| L. `Renderer::needs` の自己時間（グリフ探索） | main で解決済み（#151 が先に修正）。残りは overzoom の切り出しで、描画が再利用する実処理 | ml2drender #151 |
| M. 投影の重複（同じ点を何度も投影していないか） | 極の穴埋めはマージ済み（7b389bd、CI ベンチ globe pole reuse −3.4% 🟢、出力同一）。ほかの重複は小さい | ml2drender #162 |
| N. 滑らかさ判定の格子をフレームをまたいで持つ | 閉じた。ネイティブでは 1 フレーム約 0.3〜0.5 ms 速い（8/8 組）が、CI の WASM ベンチ（LAEA −1.5% ≈）では見分けられない。AGENTS.md の方針 | ml2drender #168（closed） |
| O. globe の sin / cos / exp（wasm32 SIMD） | マージ済み（ffda905）。CI ベンチで globe pole −11.8% 🚀、reuse −15.1% 🚀。出力は全ケース同一 | ml2drender #172 |

## 計測条件

- ネイティブ release、macOS arm64、ml2drender `16419e4`、fixtures は GL JS `e99b5ba`。
- スタイル: `fixtures/render/assets/styles/bright-v9.json` / `basic-v9.json`。ソースを `local://tiles/{z}-{x}-{y}.mvt`（maxzoom 14）に差し替え。中心は bench.ts と同じベルリン（`tile(14, 8803, 5375)`）。
- ケース: bright z14 512px、bright z15 1024px、bright z16.5 bearing 17 1024px、basic z15 1024px。
- 時間は 21 回の最速値（初回描画＝新しいレンダラ）。メモリは別の 1 回で、ライブラリ内のアロケータを数える（要求バイト、解放を差し引いた純増、ピーク）。

## 内訳（初回描画、ms）

| | bright z14 512 | bright z15 1024 | bright z16.5 | basic z15 |
|---|---:|---:|---:|---:|
| 描画全体 | 7.6 | 7.0 | 4.7 | 3.0 |
| fill（うち FillBucket::new / 縁取り） | 3.4（1.6 / 0.6） | 3.3（— / 0.9） | | 2.8（— / 1.0） |
| line（うち LineBucket::new） | 2.4（0.7） | 2.5 | | |
| ラベル（うち layout） | 2.0（1.7） | 1.5 | | |
| MVT デコード（描画とは別） | 1.5 | | | |

メモリ: リソース ~4 MiB、描画中のピーク +7–8.4 MiB、描画後に残る分 5.5 MiB（z14 512）/ 2.3 / 1.5 / 1.6 MiB。z14 の初回描画のアロケーション回数 約 63k。

## A. 塗りの縁取り — 見送り

- 縁取りで描く画素は 1 枚あたり bright z15 で約 130 万、basic で約 250 万（画像は約 100 万画素）。
- タイルマスクで捨てられるのは約 1 割だけ。
- 同じ色の面どうしが接する辺を省いても、縁取り画素の約 13%、時間で ~0.1 ms。手を入れるほどではない。

## B. 描画後に残るメモリ — PR #145

- z14 512 で FillBucket 3.26 MiB + LineBucket 1.86 MiB が残る。うち `filtered_features` が返す `BucketFeature` の配列（1 件 200 B、約 8,380 件）が 2.34 MiB。
- `filtered_features` の戻り値に `shrink_to_fit` を入れると、残る分 5.5 → 5.0 MiB、ピーク 7.0 → 6.5 MiB（z14）。他のケースは −0.1–0.2 MiB。時間は変わらない。
- もっと減らすなら、地物の番号だけを持ち描画時に `ex::Feature` を作り直す。[memory.md](memory.md) の 3 と同じ論点。未実装。
- 実装（2026-12-20）: `FillBucket::new` の最後で `features` / `groups` / `polygons` / `ring_lens`（`points` と `triangles` は main で既に詰めている）、`LineBucket::new` の最後で `features` を `shrink_to_fit`。`filtered_features` 自体には入れない（symbol 側はすぐ消費するので無駄な再確保になる）。
  - WASM（`pnpm bench`、font 読み替え版 bench.ts、7 回）: `bright z14–17, 340 XYZ` のピーク 28.2 → 27.6 MiB、`basic z14–17, 340 XYZ` 12.3 → 11.3 MiB。全体のピーク 34.6 MiB は別ケースで決まっていて変わらない。時間は全ケース ⚪/≈（遅くならない）。WASM サイズ +1 KB。
  - 出力: render-tests 全 1,877 件（`ML2D_VERIFY_REUSE=1`）で状態・`hash` とも main（16419e4）と一致。bench の RGBA も全ケース Identical。
  - `cargo fmt --check` / `clippy -D warnings` / core 237 passed。
  - コミット e476080、PR #145（shrink と 1 件化をまとめて 1 本）。
- 追加実装（同じ worktree、2026-12-20）: [memory.md](memory.md) の 3 の案。同じレイアウトグループの塗り・線のどの層も、描画で地物ごとに評価するもの（塗り: `fill-color` / `fill-opacity` / `fill-outline-color` / `fill-pattern`、線: `line-opacity` / `-width` / `-gap-width` / `-offset` / `-blur` / `-color` / `-dasharray` / `-pattern` と `line-cap`）を持たないとき、`FillBucket` / `LineBucket` は地物を 1 件だけ残す（描画はその 1 件から定数を評価するだけなので）。
  - 判定表 `render::feature_dependent_groups(&style.layers)` を `Renderer` の構築時に 1 回作り、`Ctx::with_feature_dependent_groups` で渡す。表のない `Ctx`（テスト等）は従来どおり全部残す。`feature-state` を使うペイントは feature-constant でないので、全部残す側になる。
  - bright / basic の塗り・線 87 層は、どれも地物依存のペイントを持たない（全部 1 件になる）。
  - WASM（`pnpm bench`、7 回、main / shrink のみ / shrink+1 件化）: `bright z14–17, 340 XYZ` のピーク 28.2 / 27.6 / 26.3 MiB、`basic z14–17, 340 XYZ` 12.3 / 11.3 / 10.1 MiB。時間は全ケース ⚪/≈。WASM サイズ +4 KB。全体のピーク 34.6 MiB は別ケースで決まり変わらない。
  - 出力: render-tests 全 1,877 件（`ML2D_VERIFY_REUSE=1`）で状態・`hash` とも main と一致。bench の RGBA も全ケース Identical。`clippy -D warnings` / fmt / core 237 passed。
  - 衝突: PR #138（`LineBucket` の平坦化）が `LineBucket::new` の末尾と `lines` の形を変える。後から入る方で付け替え部分を合わせる。
  - 注意: レビューで見てほしい点は、`lines` の添字をすべて 0 に付け替えている所（線の描画ループが `bucket.features[i]` を `draw_feature` に渡す。地物依存の `line-pattern` / `line-width` のときは付け替えない）。

## C. `merge_lines` — PR #143

- `symbol-placement: line` のラベル線の連結で、端点ごとに `format!` した文字列をキーにしていた。文字列を一度だけ番号に変え、`(番号, x のビット, y のビット)` をキーにした。
- 計測用ビルドで merge+sort 0.71 → 0.31 ms（bright z14 512、フォント補完時）。
- 出力: render-tests 全 1,877 件で状態・`hash` とも main と一致。
- CI ベンチ（フォント欠けのまま）: 全ケース ⚪ か ≈。bright z14 −2.9% ≈（13/15）。CI のスレッド CPU 時間は 1 ms 刻みで、この差は測れない。
- ローカルで読み替え後の bench.ts を使っても、混んだ機械では ±10% のばらつきで判定不能。静かな機械か CI で D を入れてから測り直すのがよい。

## D. ベンチのフォント欠け — PR #146

- `fixtures/render/assets/glyphs` には `Open Sans Semibold` 系と `Open Sans Bold` 系しかない。bright の道路名・水域名（z14 で 1,008 件中 918 件）は `Open Sans Regular` / `Open Sans Italic` を使うので、`scripts/bench.ts` では 404 になり整形されない。
- フォントを `Open Sans Semibold,Arial Unicode MS Bold` で代用すると bright z15 1024 の初回描画は 7.40 → 9.50 ms、ラベル描画は 0.97 → 2.88 ms（全体の約 3 割）。z14 512 のラベル描画 0.23 → 0.95 ms。
- 今のベンチはラベルの重さをほぼ測れていない。
- 影響するベンチケース: bright / basic を使うもの全部（`bright z14`〜`z16.5`、`bright z14–17, 340 XYZ`、margin・LAEA・neighboring・reuse など）。bright のフォントスタックは Italic 9 層・Semibold 8・Bold 5・Regular 3、basic は Semibold 3・Bold 1・Regular 1。
- 修正案（ブランチ `chore/bench-substitute-fonts`）: `scripts/bench.ts` の fetch で `Open Sans Regular,Arial Unicode MS Regular` と `Open Sans Italic,Arial Unicode MS Regular` を `Open Sans Semibold,Arial Unicode MS Bold`（同じ 8 範囲）に読み替える。スタイルもフィクスチャも変えない。bench は両方の版を同じ bench.ts で動かすので、base/pr の比較条件は揃う。`pnpm -r typecheck` 通過。
- 確認: `--png` で bright z15 を出すと、読み替え前は道路名・水域名が 1 つもなく、読み替え後は描かれる（`/tmp/mlvm-perf/pin/png-bench*/bright_z15.main.png` で目視）。
- 注意: 読み替え後はベンチの絶対値が変わる（ラベル分だけ重くなる）。過去の CI コメントの数値とは比べられない。ローカル（load 17–22 の混んだ機械、`--thread-cpu`、41 回）では bright z14 15.9 → 18.0 ms、z15 14.7 → 16.4 ms 程度。混んでいるので目安。

## E. ラベル整形・描画 — 内訳まで

フォント補完時（`SUBST_FONTS=1`）、PR #143 を含む状態、ネイティブ（aarch64、スカラー経路）、21 回の最速値。機械が混んでいた（load 15–22）ので絶対値は目安。

| | bright z14 512 | bright z15 1024 | bright z16.5 |
|---|---:|---:|---:|
| 初回 / 2 回目の描画 | 9.1 / 5.2 ms | 9.4 / 8.2 ms | 5.3 / 4.5 ms |
| ラベル描画（毎フレーム） | 0.98 ms（10%） | 3.01 ms（30%） | 1.49 ms（26%） |
| うちグリフのラスタ化（`draw_symbol`） | 0.87 | 2.90 | 1.41 |
| うち線ラベルの配置（`place_symbol`） | 0.05 | 0.06 | 0.02 |
| うちペイント評価（`paint_for`） | 0.01 | 0.00 | 0.01 |
| 描いたグリフ（1 回あたり） | 707 | 1,172 | 1,168 |
| シェードした画素（1 回あたり） | 43k | 156k | 83k |
| うち SDF の閾値未満で捨てた割合 | 26% | 25% | 21% |

- ラベル描画は 2 回目の描画でも同じだけかかる（配置の再利用が効かない部分）。連続描画では毎フレームのコスト。
- 中身はほぼ全部グリフのラスタ化。線ラベルの配置計算やペイント評価は無視できる。
- ネイティブでは 1 画素あたり約 18 ns。`sample` でサンプリングすると `raster::triangle::<2, draw_symbol の shade>` の内側ループが最多、次いで `symbol::draw::sample`（インライン化されていない）、`triangle_setup`。
- bright の道路名は `text-halo-width: 1` なので halo と本体を分けた 2 パスにはならない（分かれるのは halo > 1 の水域名・地名・国名）。
- 注意: WASM は `x4::triangle` と `sample_glyph4` の SIMD 経路で、ネイティブのスカラー経路とは別物。ネイティブで速くしても WASM に効くとは限らない。WASM での比率は F（z15 で 18%）。
- 関連: 大画面の Americana での線・ラベル描画の WASM 内訳は [continuous-rendering.md](continuous-rendering.md) の 6-5 / 6-6（別セッション）。ラベル描画のピクセル処理の最適化はそちらと重なるので、着手前に確認すること。
- 計測パッチの追加分: `draw.rs` に `prof::t(13)`（place_symbol）、`t(14)`（draw_symbol）、`t(19)`（paint_for）と画素カウンタ `prof::ex(4/6/7)`。`RUNS` と `CASE` 環境変数でケースと回数を絞れる（`sample <pid>` 用）。

## F. WASM の内訳 — 計測済み

名前付きの WASM（`CARGO_PROFILE_WASM_STRIP=none`）を PR #143 から作り、フォント読み替え版の bench.ts を `node --cpu-prof --cpu-prof-interval 200` で回して関数ごとに集計した（`render_inner` 以下に対する割合、初回描画 80 回 × 2 variant）。

| | bright z14 512 | bright z15 1024 |
|---|---:|---:|
| `draw_fill`（`FillBucket::new` を含む） | 46% | 39% |
| うち earcut | 12% | 4% |
| 線（`line::draw_feature` 以下） | 17% | 22% |
| `place_symbols`（ラベル配置・レイアウト） | 17% | 7% |
| `draw_symbol`（グリフのラスタ化） | 6% | 18% |
| `filtered_features` | 10% | 4% |
| dlmalloc（`malloc`、呼び出し元に散らばる） | 12% | 7% |

- WASM でも z15 ではグリフのラスタ化が 2 割近い。ネイティブ（30%）より比率は低いが、毎フレームかかる。
- `malloc` の呼び出し元は `filtered_features`（8%）、`draw_line` のバケツ構築（8%）、`draw_fill` のバケツ構築（7%）、symbol の `Builder::build`（5%）などに散らばり、1 箇所を直して大きく減る形ではない。
- 集計スクリプト: 計測ディレクトリの `cpuprof.py`（関数ごとの self / 指定名の inclusive）と `callers.py`（指定関数の時間を呼び出し元へ配分）。再現方法は計測ディレクトリの README。

## G. earcut — 見送り

ネイティブ bright z14 512 の初回描画で、earcut は約 0.9 ms（`FillBucket::new` 1.7 ms の約半分）。リングの頂点数別（個数, µs）: ≤4 (96, 2)、5 (1,821, 58)、6–8 (1,111, 84)、9–16 (1,383, 290)、17–64 (230, 191)、>64 (4, 22)、穴あり (100, 254)。

- 四角形（閉じて 5 点）は 1 個 32 ns と既に安い。四角形の特別扱いで減るのは 60 µs 程度。
- 時間は 9 点以上と穴ありに散っている。バケツはキャッシュされるので 2 回目以降はかからない。

## I. bench の全体ピークメモリを決めているケース

`pnpm bench` の「Overall」の `Peak WASM memory` 34.6 MiB（main 16419e4）は `GeoJSON 10k labels`（Noto Sans の点ラベル 1 万件）で決まる。各ケースを単独で回したピーク: `GeoJSON 10k labels` 34.6、`GeoJSON lines, 8 layers` 18.6、`bright LAEA Europe z15` 17.1、`bright z15` 13.3、`bright fill only z14` 11.5、`bright z14, neighboring data tiles` 11.3、`hillshade + color-relief` 9.0、`bright LAEA…, margin 64` 8.0、`raster` 7.3、`raster Conus Albers` 7.1、`Tokyo 512 Japanese labels` 6.1 MiB。

- 全体のピークを下げたいなら symbol バケット（1 文字あたりの `Quad` など、[memory.md](memory.md) の 4）が対象で、PR #137（34.6 → 30.1 MiB）がそこを狙っている。塗り・線の B は全体のピークを動かさない（XYZ ケースのピークは下がる）。
- PR #136 の「WASM ピークメモリのゲート」は実質このケースを見ることになる。
- 再現: `node scripts/bench.ts a=.:W b=.:W --filter '<case>' --samples 1 --threshold 1 | grep 'Peak WASM memory'`（W は WASM のパス）。

## J. `filtered_features` — 下書き PR #149

WASM の bright z14 初回描画で `filtered_features` は `render_inner` の約 10%。中身（`children.py` で直下の内訳）は、フィルタの一括評価（`MatcherScan::evaluate_many`）約 3 割、地物ごとのクロージャ約 5 割。クロージャの中は自己時間 45%、`__rust_realloc` 34%（`out` を倍々で伸ばすたびに 200 B の要素を全部コピー）、`PropertyMap::by_name` 11%（`layer.layout(sort_key_prop)` を地物ごとに名前で引いていた）。

- 変更（main 666a996 から、コミット 7fb046a）: 受け入れ数が分かるとき（フィルタの一括評価の結果の長さ、またはフィルタなしで全件）に `Vec::with_capacity` で 1 回だけ確保。ソートキーのプロパティはループの外で 1 回引く。
- 出力: render-tests 全 1,877 件で状態・`hash` とも main（666a996）と一致。core 240 passed、fmt / clippy クリーン。
- 効果（名前付き WASM、`node --cpu-prof`、各 120 回）: `filtered_features` の比率 9.4% → 7.6%。クロージャ内の realloc 45 ms → 0、`by_name` 15 ms → 0、代わりに 1 回の `malloc` 13 ms。初回描画の約 1.5%。
- 機械が load 30〜55 で、時間のベンチでは判定できない大きさ。AGENTS.md の「誤差の範囲の効果は採用しない」に当たりうるので下書きにして、採否をユーザーに任せた。
- 先に考えた「地物依存でないグループでは `BucketFeature` を最初から作らない」は、線のバケツ構築が地物のプロパティ（GeoJSON のクリップ範囲）と地物依存の layout を読むため、作る処理自体は残る。無駄だったのは配列の伸長コピーが主で、それはこの変更で消える。
- ついでに見えたもの: `filtered_features` の中で VM の `FilterBatch::compile_batches::split`（約 8%）と `constraints::analyze`（約 2%）が走っている。レンダラごとの初回だけのはずで、bench はケースごとに新しいレンダラを作るので毎回出る。実際の利用では 1 回限りなので未対応。

## K. bench を現実の使い方に近づける — PR #153

単一ビューのケースは、サンプルごとに新しい `MapRenderer` を作り、その最初の描画を測っていた。そのため、長く動くレンダラなら 1 回で済む処理（グリフ・スプライトのデコード、フィルタの一括コンパイル、ペイントのプラン、GeoJSON の索引、新しい WASM ヒープの伸長）が毎回入っていた。

- 変更（main 666a996 から、コミット 7d0e923）: 単一ビューのケースは、変種ごとにレンダラを 1 つ `cache: {ttlMs: Infinity, tiles: 'none'}` で作る。計測外で 1 回描いてから測る。タイルは描画ごとに捨てられるので、各サンプルはタイルの取得・デコード、バケツ構築、ラベル配置をやり直す。スタイル・スプライト・グリフは残る（タイルサーバーや、新しい場所へ移動した地図と同じ条件）。
- 起動直後の測定は `bright z14, cold start`（従来の測り方）と、XYZ 系列の「Time to first tile including initialization」に残す。`then` のケース、XYZ 系列、`--zero-ttl` は変えない。
- 確認: 温まったレンダラの出力は従来の初回描画と画素単位で一致（`--png` をバイト比較）。`bright z15` は 1 サンプル 12.5 ms で、バケツを再利用したとき（1.7 ms）とは違い、作り直していることも確認した。
- プロファイル（bright z14）: `compile_batches` 14.8 → 0.3 ms、`filtered_features` の比率 9.4% → 6.7%、グリフのデコードは半分。
- 数値（main 同士、`--thread-cpu`、15 回、混んだ機械）: bright z14 16.0 → 15.5、bright z15 15.9 → 12.5、basic z15 9.8 → 7.9、GeoJSON 10k labels 24.9 → 13.2、raster 11.0 → 10.5、hillshade 42.0 → 41.0 ms。過去の CI コメントとは比べられなくなる（#146 も同じ）。
- ついでに見えたもの: 温まった状態でも `Renderer::needs` が全体の約 6%、`provide` が約 9%（タイルの受け渡しとデコードを含む）。`needs` の中身は未調査。
- #146 と同じ `scripts/bench.ts` を触るが、変更箇所は離れている（fetch ハンドラと計測ループ）。

## L. `Renderer::needs` の自己時間 — main で解決済み（#151）

温めたレンダラで `needs` を分けて測った結果（ネイティブの計測ハーネスは `render-breakdown-16419e4/` の warm テスト。負荷の高いマシンなので値は幅で示す）:

| | bright z14 512 | bright z15 / basic z15 |
|---|---:|---:|
| `needs` 全体 | 1.1–1.7 ms | 1.1–1.4 ms |
| グリフ探索（`glyph_dependencies`） | 1.1–1.6 | 小さい |
| うち `prepare_labels` | 0.40–0.58 | |
| うちコードポイント収集 | 0.60–0.93 | 0.15 |
| `FrameTiles::get`（overzoom の切り出し） | 小さい | 0.8–1.1 |

- コードポイント収集が重いのは、`unicode::verticalized` が 83 項目の表を 1 文字ずつ線形に探していたため。縦書きでないとき（`vertical_forms` が偽）も探していた。
- 範囲で先に弾く修正を試作すると、z14 で 0.61→0.09 ms、WASM の `needs` の自己時間は 151→52 ms（名前付き WASM の CPU プロファイル、bench の bright z14）になった。全描画テスト 1,877 件の状態とハッシュは同じだった。
- ただし PR を出す前に main へ入った #151 が同じ問題を直していた（`vertical_forms` が偽なら呼ばない、表は二分探索、ASCII はビットセット）。そのため試作は破棄した。
- main（8b1a009）で測り直した結果。同じ名前付き WASM の CPU プロファイル。関数名は #154 で `Renderer::frame_needs` に変わった。

  | | `needs` の自己時間 ÷ `render_inner` |
  |---|---:|
  | 666a996（bright z14） | 151 / 3,513 ms = 4.3% |
  | 試作（bright z14） | 52 / 3,046 ms = 1.7% |
  | main 8b1a009（bright z14） | 20.5 / 1,262 ms = 1.6% |
  | main 8b1a009（Tokyo 512 Japanese labels） | 3.6 / 513 ms = 0.7% |

  bright z14 の `needs` の残りは `prepare_labels`（描画が再利用する）。Tokyo では `FrameTiles::get`（overzoom の切り出し）と `prepare_labels` が半分ずつ。
- z15 以上の `needs` は overzoom タイルの切り出し（`mvt::slice_layer`）が大半。切り出した層は `src.vector_layers` に保存され、描画で再利用されるので、二重の処理ではない。
- 次の候補: 切り出しそのものの高速化と、MVT デコード（tinymvt の `LayerEntry::decode`、温めた状態で約 10%）。まだ手を付けていない。

## main の JS テスト失敗（#151 以降）— #157 で修正

`packages/ml2drender/tests/shared-instance.ts` が main で落ちていた。二分探索で特定した原因は #151（e66a745）。リークではない。`ttlMs: 0` で描画を繰り返したときの WASM メモリ:

| | 1 回目 | 2 回目 | 3〜200 回目 |
|---|---:|---:|---:|
| #151 の前 | 8.81 MiB | 8.81 | 8.81 |
| #151 の後 | 8.13 MiB | 8.81 | 8.81 |

1 回目が下がっただけで、テストが 1 回目を基準に完全一致を見ていた。3 回描画してから基準を取るよう #157 で直した。

## M. 投影の重複 — 計測済み（main 16569c8）

`Warp::world_to_crs`（メルカトル座標を投影する唯一の入口）に記録を入れ、1 フレームで投影した点を数えた。点はビット単位で同じものを同じ点とする。再現: `docs/measurements/render-breakdown-16419e4/projection-duplicates-16569c8.patch` を ml2drender main に当て、`CARGO_TARGET_DIR=… cargo test --release -p ml2drender --test tmp_projdup -- --ignored --nocapture`（`CASE=` で絞る、`ROUNDS=40` で A/B、`BTALL=1` で呼び出し元ごとの集計）。ネイティブ、負荷の高いマシン。

| ケース | 1 フレームの投影 | 点の種類 | 主な重複 |
|---|---:|---:|---|
| bright LAEA z15 1024 | 46,819 | 24,980 | タイルの滑らかさ判定の格子（38,464 回 / 21,025 種） |
| globe 北極 z-0.5 | 132,093 | 103,534 | 極の穴埋め（25,176 回 / 2,307 種） |
| globe z1 Berlin | 69,290 | 50,898 | 極の穴埋めと塗り |

- **globe の極の穴埋め（`draw_fill` の `emit_pole`）**: 三角形の辺ごとに両端を投影しなおすため、1 点を約 11 回投影していた。点の番号ごとに結果を覚えると、出力は同一のまま、同じプロセスでの交互測定（スレッド CPU 時間、40 組）で 北極 z-0.5 が 13.54→13.05 ms（−3.6%、40/40 組）、z1 が 7.32→7.12 ms（−2.8%、39/40 組）。PR にした（全描画テスト 1,877 件で同一、WASM ベンチ `globe world pole z-0.5` −2.7%、reuse −2.9% 🟢）。外周線パス用の投影結果（`projected`）は、タイル境界の多角形では別の頂点列（edge mesh）なのでそのままは使えない。
- **非 globe のタイルの滑らかさ判定（`grid_smoothness`）**: 1 タイルあたり 49×49 = 2,401 点。格子は各辺 1/4 タイルの余白を持つので、隣のタイルと重なる部分を二重に投影する（16 タイルで 38,416 回、種類は 145² = 21,025）。所要は 1 フレーム 0.53 ms（描画 16 ms の約 3%）。判定結果のキャッシュ（`Ctx::smooth_tiles`）はフレームごとに作り直すので、同じ視点でも毎回やり直す。重なりを共有して減らせるのは約 0.24 ms。フレームをまたいで持つには、判定とスクリーン近似（`TileScreenQuad`）が視点に依存することを考える必要がある。
- **線**: LAEA では多くの線レイヤーがタイルの二次近似（`TileScreenQuad`）を使い、投影をほとんど呼ばない。globe の線は 1 点あたり 1.05〜1.15 回で、重複は小さい。
- **レイヤーをまたぐ重複**（同じ地物を別レイヤーで描く）: LAEA z15 で約 2,800 回（全体の 6%）。投影 1 回は約 14 ns なので約 0.04 ms。
- 投影 1 回の費用（LAEA）は約 14 ns。LAEA z15 では投影全体でも約 0.65 ms（4%）。


## N. 滑らかさ判定の格子をフレームをまたいで持つ — PR #168（閉じた）

- M の `grid_smoothness` を 2 つに分けた。格子（49×49 点の投影結果と Rough / Smooth / Flat の判定）は投影法とタイルだけで決まり、視点には依存しない。スクリーン近似（`TileScreenQuad`）は視点ごとに格子から作りなおす。
- `Renderer` が格子を `(TileId, 投影の重複番号)` ごとに持ち続ける。投影法（`projjson`）が変わったら捨てる。前のフレームで使わなかったタイルも捨てる。
- 全描画テスト 1,877 件で同一。視点を 5 回動かして新しいレンダラの出力と比べるテストを追加した。
- ネイティブ（LAEA、`tmp_loop.rs` `CASE=laea`）では交互測定 8/8 組で 0.3〜0.5 ms 速い（1 フレームは約 16 ms）。CI の WASM ベンチでは LAEA −1.5% ≈ で、雑音と見分けられない。AGENTS.md の方針では、雑音以内の試作は採らない。

## O. globe の sin / cos / exp を wasm32 SIMD で — マージ済み（#172、ffda905）

**理由**: main の `globe world pole z-0.5 (reuse)` を名前付き WASM（`CARGO_PROFILE_WASM_STRIP=none`）と `node --cpu-prof` で取ると、投影 `world_to_crs` が全体の 17.9% を占めていた。内訳は `exp` 6.4%、`rem_pio2` 4.9%、`cos` 3.7%、`sin` 2.2%。wasm32 の `f64::sin_cos` は libm の `sin` と `cos` を別々に呼ぶ。どちらも π/2 での引数の簡約（`rem_pio2`）をやりなおしている。

**変更**:
- `trig::FastSinCos`（スカラー）: 簡約を 1 回にまとめ（Cody–Waite）、fdlibm のカーネルで sin と cos を求める。`projection.rs` の `sin_cos` はすべてこれに置き換えた。
- `trig::x2`（wasm32 + simd128 のときだけ）: f64x2 の分岐なしの `sin_cos` と `exp`。
- `Projection::project_world_rows` などの一括投影 API: globe（globeness ≥ 0.9999）では 2 点ずつ投影する。視点の中心近く（`z > 0.9999`、スカラー側が haversine に切り替わる所）と引数が範囲外の組は、スカラーに戻す。
- globe の線の頂点と塗りの頂点は、いったん集めてから一括で投影する。

**マイクロベンチ**（WASM、1 点あたり ns、`/tmp/mlvm-perf/simdbench`。リポジトリには入れていない）:

| 入力 | `f64::sin_cos` | スカラー | f64x2 |
|---|---:|---:|---:|
| 連続した角度 | 8.6 | 5.7 | 2.9 |
| ランダムな角度 | 14–15 | 14.5–16 | 2.9–3.2 |

**結果**（WASM `pnpm bench --paired --thread-cpu --samples 30`、main cad54da と比較、高負荷マシン）:

| ケース | 変化 |
|---|---|
| globe world pole z-0.5 | 23.5→20.3 ms（−14.4% 🚀、29/30 組） |
| globe world pole z-0.5 (reuse) | 19.4→16.3 ms（−16.5% 🚀、29/30 組） |
| globe translucent fills z1 | −10.1% ≈ |
| LAEA 各ケース | ⚪ / ≈ |

- RGBA は全ケース同一。WASM サイズは +7 KB。ピークメモリは変わらない。
- スカラーの `FastSinCos` だけの段階では reuse −4.0% 🟢 だった。
- #166（一部の `sin_cos` を代数式に置き換えた）と衝突したので、main e3ca0b5 に rebase した。代数式はそのまま残し、残った `sin_cos` を置き換えた。rebase 後の再確認: ネイティブの描画テストは hash の差 0。compare-wasm は全件同一。ベンチは globe pole 33.4→27.5 ms（−18.3% 🚀）、reuse 23.7→19.5 ms（−18.3% 🚀）、LAEA と translucent fills は ≈ / ⚪。

**確認**:
- `compare-wasm.ts main.wasm this.wasm`: 上流テストすべて（standard 1,303、hillshade 800、raster 876）で同一、失敗 0。
- ネイティブ `render-tests` 1,877 件: 状態と hash が main と同一。
- clippy `-D warnings`: ネイティブと wasm32 の両方で通る。

**mercator の塗りの遅れ（最初の CI で見つけて直した）**: 最初の CI ベンチで `bright fill only z14` が +11.8% 🔴 になった。mercator の処理は変わらないはずだったが、原因が 2 つあった。
- 一括投影のために、地物ごとに `fill-translate` を評価しなおしていた（プロパティ名の `format!` を含む）。頂点の列も 2 回なめていた。評価はタイルごとに 1 回にし、mercator は以前どおり 1 点ずつ直接変換するようにした。
- それでも +2% ≈ が残った（30 組中 8 組だけ速い）。名前付き WASM のプロファイルで比べると、main ではインライン展開されている `Transform::world_to_screen` が、独立した関数として `draw_fill` の約 3% を占めていた。投影ありの分岐を `#[inline(never)]` の補助関数に分けると、mercator の分岐がまたインライン展開され、60 組で main と互角になった（27/60、30/60）。
- 教訓: 小さな関数に分岐を足すと、WASM ではインライン化の判断が変わり、呼び出し元の頂点ループが遅くなることがある。名前付き WASM のプロファイルで、関数が呼び出し元に展開されずに独立して現れていないか確かめる。
- 最終版の確認（main 7b389bd と比較）: ネイティブ描画テストは hash の差 0。compare-wasm は全件同一。ベンチは globe pole −15.4% 🚀、reuse −20.1% 🚀。bright z15、塗りだけ、線だけ、LAEA は ⚪ / ≈。

**残り**（未着手）: 線幅調整のための頂点ごとの `exp`、逆投影の `merc`（tan / fmod、プロファイルの 6%）、一括 API を使う箇所を増やす。
