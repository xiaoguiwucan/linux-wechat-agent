#!/bin/sh
set -eu
cd "$(dirname "$0")"
mkdir -p models
cd models
download() {
  name=$1
  expected=$2
  if [ ! -f "$name" ]; then
    curl -fLsS --retry 3 --continue-at - "https://modelscope.cn/models/Qwen/Qwen3-VL-2B-Instruct-GGUF/resolve/master/$name" -o "$name.part"
    echo "$expected  $name.part" | sha256sum -c -
    mv "$name.part" "$name"
  fi
  echo "$expected  $name" | sha256sum -c -
  chmod 644 "$name"
}
download Qwen3VL-2B-Instruct-Q4_K_M.gguf 089d75c52f4b7ffc56ba998ffc50aae89fcafc755f9e7208aacca281dca6c2ae
download mmproj-Qwen3VL-2B-Instruct-Q8_0.gguf f9a68fabba69c3b81e153367b2c7521030b0fa8bb0de400c9599c8e6725f9c82
