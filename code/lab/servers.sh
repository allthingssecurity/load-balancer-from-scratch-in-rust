#!/bin/bash
# Three servers on one machine, all of them nginx: bash servers.sh WORKERS
cd ~/lab; ulimit -n 65536; mkdir -p www
head -c 1024 /dev/zero | tr '\0' x > www/k; head -c 1000000 /dev/zero | tr '\0' x > www/m
cat > servers.conf <<X
worker_processes $1; pid $PWD/servers.pid; error_log /dev/null; events { worker_connections 8192; }
http { access_log off; keepalive_requests 100000000;
  server { listen 7301 reuseport backlog=8192; listen 7302 reuseport backlog=8192; listen 7303 reuseport backlog=8192; location / { root $PWD/www; } } }
X
[ -f servers.pid ] && kill "$(cat servers.pid)" && sleep 1
nginx -c "$PWD/servers.conf"
