# ml2drender 16419e4 の描画内訳計測

結果とまとめ: [`docs/render/perf-breakdown-16419e4.md`](../../render/perf-breakdown-16419e4.md)。

## ファイル

- `profile-breakdown2.patch` — 計測用の一時パッチ（コミットしない）。`crates/core/src/lib.rs` に `prof` モジュール（24 個のタイマー、ライブラリ内のアロケータの計数）を足し、各段に計時を入れる。テスト `crates/core/tests/tmp_profile.rs`（`#[ignore] fn profile`）が 4 ケースを 1 回（メモリ計数あり）+ 21 回（計時のみ、最速値）描画する。
- `merge-lines.patch` — PR #143 のコード部分。

## 再現

```sh
# ml2drender を 16419e4 で checkout し、fixtures/render を用意しておく
git apply /path/to/profile-breakdown2.patch
cargo test --release -q -p ml2drender --test tmp_profile -- --ignored --nocapture
# 欠けたフォントスタックを Open Sans Semibold,Arial Unicode MS Bold で代用する
SUBST_FONTS=1 cargo test --release -q -p ml2drender --test tmp_profile -- --ignored --nocapture
# filtered_features の戻り値に shrink_to_fit を入れた場合
SHRINK=1 cargo test --release -q -p ml2drender --test tmp_profile -- --ignored --nocapture
# 整形されなかったラベルを表示する
DUMPTEXT=1 cargo test --release -q -p ml2drender --test tmp_profile -- --ignored --nocapture
```

注意: パッチの `anchors.rs` 部分は計時用。#143 を入れた状態で測るときは `merge-lines.patch` も当てる。

## 追加（ラベル描画の内訳）

- `profile-breakdown3-on-143.patch` — PR #143（`23d7cfe`）に当てる版。上記に加えて `symbol/draw.rs` の内訳タイマー（13: place_symbol、14: draw_symbol、19: paint_for）、グリフ画素カウンタ、`RUNS` / `CASE` 環境変数を足したもの。

```sh
git checkout 23d7cfe   # PR #143
git apply profile-breakdown3-on-143.patch
SUBST_FONTS=1 cargo test --release -q -p ml2drender --test tmp_profile -- --ignored --nocapture
# サンプリング（macOS）: テストバイナリを crates/core で回して sample する
SUBST_FONTS=1 CASE="bright z15" RUNS=1500 <test binary> --ignored --nocapture & sample $! 8 -file out.txt
```

## WASM の CPU プロファイル（F）

```sh
# 名前付き WASM（ml2drender のチェックアウトで）
CARGO_PROFILE_WASM_STRIP=none cargo build -p ml2drender-wasm --target wasm32-unknown-unknown --profile wasm
W=target/wasm32-unknown-unknown/wasm/ml2drender_wasm.wasm
# bench.ts は 2 variant 必須なので同じものを 2 つ渡す
node --cpu-prof --cpu-prof-dir=prof --cpu-prof-interval 200 scripts/bench.ts a=.:$W b=.:$W --filter '^bright z15$' --samples 80 --threshold 1
python3 cpuprof.py prof/*.cpuprofile "render_inner,draw_fill,4line12draw_feature,draw_symbol,place_symbols,earcut,filtered_features,dlmalloc" 30
python3 callers.py prof/*.cpuprofile dlmalloc "dlmalloc,__rust_alloc,__rust_realloc,RawVec,finish_grow,grow_one,reserve,Vec,clone,collect,extend,from_iter,SpecFrom,SpecExtend"
```

`cpuprof.py` / `callers.py` / `children.py`（指定関数の直下の内訳）はこのディレクトリにコピーしてある。

## B の変更

- `shrink-bucket-vectors.patch` — main（16419e4）に当てる。メモリの比較は `pnpm bench main=… pr=…` の XYZ ケースの `Peak WASM memory`（機械の混み具合に左右されない）。
