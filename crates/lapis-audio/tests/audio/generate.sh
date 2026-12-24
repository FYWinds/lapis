#!/bin/sh
# Generates the audio files next to this script with ffmpeg. The files are
# checked in. The script documents how they were made and can generate more.
set -e
cd "$(dirname "$0")"
make() { ffmpeg -v error -y -bitexact "$@"; }

# 1 kHz, with the right channel at half the amplitude, cut at samples 33333 and
# 53333. No codec has a frame boundary there, so a gapless join cannot work by
# accident.
tone="aevalsrc=0.5*sin(2*PI*1000*t)|0.25*sin(2*PI*1000*t):s=44100:d=2"
first="$tone,atrim=end_sample=33333"
second="$tone,atrim=start_sample=33333:end_sample=53333,asetpts=PTS-STARTPTS"
make -f lavfi -i "$first" -c:a libmp3lame -b:a 128k first.mp3
make -f lavfi -i "$second" -c:a libmp3lame -b:a 128k second.mp3
make -f lavfi -i "$first" -c:a aac -b:a 128k first.m4a
make -f lavfi -i "$first" -c:a flac -sample_fmt s16 first.flac
make -f lavfi -i "$first" -c:a alac -sample_fmt s16p first-alac.m4a
make -f lavfi -i "$first" -c:a libvorbis -b:a 128k first.ogg

# Every position sounds different, so tests can tell where a seek landed.
sweep="aevalsrc=0.4*sin(2*PI*(200*t+150*t*t))+0.02*random(0):s=44100:d=6"
make -f lavfi -i "$sweep" -c:a libmp3lame -b:a 48k sweep-cbr.mp3
make -f lavfi -i "$sweep" -c:a libmp3lame -b:a 48k -write_xing 0 -id3v2_version 0 sweep-bare.mp3
make -f lavfi -i "$sweep" -c:a libmp3lame -q:a 7 sweep-vbr.mp3
make -f lavfi -i "$sweep" -c:a aac -b:a 48k sweep.m4a
make -f lavfi -i "$sweep" -c:a aac -b:a 48k sweep.aac
make -f lavfi -i "$sweep" -c:a libvorbis -q:a 0 sweep.ogg
make -f lavfi -i "aevalsrc=0.4*sin(2*PI*(200*t+150*t*t)):s=16000:d=4" \
	-c:a flac -sample_fmt s16 sweep.flac

# Only the center and LFE channels contain sound.
make -f lavfi -i "aevalsrc=0|0|0.5*sin(2*PI*1000*t)|0.5*sin(2*PI*50*t)|0|0:c=5.1:s=44100:d=0.2" \
	-c:a flac -sample_fmt s16 surround.flac

# HE-AAC that is not marked as such, encoded with fdk-aac, which does not come
# with ffmpeg. he.aac and he-v2.aac are 1.5 seconds of the tone. he-sweep.aac at
# 48 kbit/s is two sweeps with noise:
#   aevalsrc=0.3*sin(2*PI*(200*t+150*t*t))+0.1*(random(0)-random(1))
#     |0.15*sin(2*PI*(2000*t-150*t*t))+0.05*(random(2)-random(3)):s=44100:d=4
make -i he.aac -c copy he.m4a

make -f lavfi -i "$first" -t 0.1 -c:a eac3 -b:a 96k -f mp4 dolby.mp4
