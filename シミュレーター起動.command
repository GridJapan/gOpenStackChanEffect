#!/bin/zsh -l
# シミュレーターを出し、最適化ループを回す。--display で出す画面を選べる。終了は窓をクリックして esc
cd "$(dirname "$0")" && cargo run --release -p stackchan-sim -- view "$@"
