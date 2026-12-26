#!/bin/bash
# Prepares one of the three machines (Ubuntu): bash setup.sh
set -e
sudo apt-get update -qq
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq nginx libnginx-mod-stream haproxy wrk nghttp2-client cargo openssl >/dev/null
sudo systemctl disable --now nginx haproxy
mkdir -p ~/lab; cd ~/lab
nginx -v; haproxy -v | head -1; cargo --version
