# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Reference rig: the app's ONNX models through the real ONNX Runtime (Python), with libljq4.so built
# from the repo's own sources at run time (see run.sh). Pinned to the runtime the phone ships.
FROM python:3.12-slim

RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake make clang ffmpeg \
 && rm -rf /var/lib/apt/lists/*

RUN pip install --no-cache-dir onnxruntime==1.26.0 onnx==1.19.1 numpy==2.3.5

WORKDIR /work
