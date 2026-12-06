#!/bin/sh
set -e

FF=/usr/lib/ffmpeg/8.0/bin/ffmpeg
cd /tmp/motion-bench

$FF -hide_banner -loglevel error -y \
  -f lavfi -i color=c=gray:s=1280x720:r=25:d=10 \
  -c:v libx264 -preset ultrafast -pix_fmt yuv420p static.mp4

$FF -hide_banner -loglevel error -y \
  -f lavfi -i color=c=gray:s=1280x720:r=25:d=10 \
  -vf "drawbox=x='mod(t*160,1200)':y=300:w=120:h=120:color=white:t=fill" \
  -c:v libx264 -preset ultrafast -pix_fmt yuv420p moving.mp4

$FF -hide_banner -loglevel error -y \
  -f lavfi -i color=c=gray:s=1280x720:r=25:d=10 \
  -vf "drawbox=x=0:y=0:w=1280:h=720:color=white:t=fill:enable='between(t,5,5.2)'" \
  -c:v libx264 -preset ultrafast -pix_fmt yuv420p flash.mp4

ls -lh static.mp4 moving.mp4 flash.mp4
