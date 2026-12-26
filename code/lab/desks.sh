#!/bin/bash
# Starts one of the three desks with N threads: bash desks.sh usher|nginx|haproxy N ADDRESS-OF-THE-SERVERS
# Ports: 7500 letters, 7501 closed envelopes, 7543 sealed letters.
cd ~/lab; ulimit -n 65536; N=$2; B=$3
mkdir -p seal; [ -f seal/key.pem ] || openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 30 -subj /CN=localhost -keyout seal/key.pem -out seal/cert.pem 2>/dev/null
cat seal/cert.pem seal/key.pem > seal/both.pem
pkill -x usher; [ -f nginx.pid ] && kill "$(cat nginx.pid)"; pkill -x haproxy; sleep 1
case $1 in
usher)
  D="team main turns
doctor $B:7301
doctor $B:7302
doctor $B:7303"
  printf 'open to all\ndesks %s\ndoor 7500\nlayer seven\n%s\n' "$N" "$D" > seven.conf
  printf 'open to all\ndesks %s\ndoor 7501\nlayer four\n%s\n' "$N" "$D" > four.conf
  printf 'open to all\ndesks %s\ndoor 7543\nlayer seven\nseal localhost seal\n%s\n' "$N" "$D" > sealed.conf
  for c in seven four sealed; do nohup ./usher run $c.conf > $c.out 2>&1 & done ;;
nginx)
  UP="server $B:7301 max_fails=0; server $B:7302 max_fails=0; server $B:7303 max_fails=0;"
  P='location / { proxy_pass http://u; proxy_http_version 1.1; proxy_set_header Connection ""; proxy_set_header X-Forwarded-For $remote_addr; proxy_buffer_size 32k; proxy_buffers 8 32k; proxy_max_temp_file_size 0; }'
  cat > nginx.conf <<X
load_module /usr/lib/nginx/modules/ngx_stream_module.so;
worker_processes $N; pid $PWD/nginx.pid; error_log /dev/null; events { worker_connections 8192; }
http { access_log off; keepalive_requests 100000000; upstream u { $UP keepalive 512; keepalive_requests 100000000; }
  server { listen 7500 backlog=8192; $P }
  server { listen 7543 ssl backlog=8192; http2 on; ssl_certificate $PWD/seal/cert.pem; ssl_certificate_key $PWD/seal/key.pem; $P } }
stream { access_log off; upstream s { $UP } server { listen 7501 backlog=8192; proxy_pass s; } }
X
  nginx -c "$PWD/nginx.conf" ;;
haproxy)
  S="server a $B:7301
  server b $B:7302
  server c $B:7303"
  cat > haproxy.cfg <<X
global
  nbthread $N
  maxconn 16000
defaults
  timeout connect 5s
  timeout client 60s
  timeout server 60s
frontend open
  mode http
  bind :7500
  bind :7543 ssl crt $PWD/seal/both.pem alpn h2,http/1.1
  option forwardfor
  default_backend b
backend b
  mode http
  http-reuse always
  $S
listen closed
  mode tcp
  bind :7501
  $S
X
  haproxy -D -f haproxy.cfg ;;
esac
sleep 1
