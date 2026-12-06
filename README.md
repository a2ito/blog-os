# blog-os

Philipp Oppermann の「[Writing an OS in Rust](https://os.phil-opp.com/)」（第2版）をなぞって x86_64 の OS を Rust で作りながら、章ごとに日本語のテキストを書くリポジトリ。

- `docs/`：テキストの原稿（[mdBook](https://rust-lang.github.io/mdBook/)）
- リポジトリの直下：作っている OS のコード（章のプルリクエストとともに増えていく）

## テキストを手元で読む

```sh
cargo install mdbook --version 0.5.4 --locked
mdbook serve docs --open
```

## ライセンス

- コード（`docs/` 以外）：MIT License（[LICENSE-MIT](LICENSE-MIT)）と Apache License 2.0（[LICENSE-APACHE](LICENSE-APACHE)）のデュアルライセンス。元記事のコード（Copyright (c) 2019 Philipp Oppermann）をもとにしている
- 文章（`docs/` 以下）：CC BY-NC 4.0（[LICENSE-CC-BY-NC](LICENSE-CC-BY-NC)）
