// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.smart;

import java.io.*;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.Arrays;

/** Standalone app_process probe. Names and signatures must match inference_jni.cc. */
public final class InferenceNative {
    private static native long open(byte[] model, int kind, boolean parallel);
    private static native boolean audio(long session, float[] wave, float[] result, boolean callerOnly);
    private static native boolean text(long session, int[] ids, float[] result);
    private static native boolean semantic(long session, float[] input, int rows, float[] result);
    private static native void close(long session);

    private static byte[] read(File file) throws IOException {
        byte[] bytes = new byte[(int) file.length()];
        try (DataInputStream in = new DataInputStream(new FileInputStream(file))) {
            in.readFully(bytes);
        }
        return bytes;
    }

    private static void run(long session, int kind, String id, File input, File dest) throws IOException {
        ByteBuffer data = ByteBuffer.wrap(read(input)).order(ByteOrder.LITTLE_ENDIAN);
        int[] ids = new int[kind == 2 ? data.remaining() / 8 : 0];
        float[] x = new float[kind == 2 ? 0 : data.remaining() / 4];
        if (kind == 2) {
            for (int i = 0; i < ids.length; ++i) ids[i] = Math.toIntExact(data.getLong());
        } else {
            data.asFloatBuffer().get(x);
        }
        int rows = kind == 3 ? x.length / 384 : 1;
        int width = kind == 3 ? 27 : 384;
        int[] shape = kind == 2 ? new int[]{1, ids.length, width} : new int[]{rows, width};
        float[] y = new float[width * (kind == 2 ? ids.length : rows)];
        long[] timings = new long[5];
        float[] first = null;
        for (int i = -1; i < timings.length; i++) {
            Arrays.fill(y, Float.NaN);
            long start = System.nanoTime();
            boolean ok = kind == 1 ? audio(session, x, y, false)
                    : kind == 2 ? text(session, ids, y) : semantic(session, x, rows, y);
            long elapsed = System.nanoTime() - start;
            if (!ok) throw new IOException("Inference failed on " + id);
            for (float v : y) if (!Float.isFinite(v)) throw new IOException("Non-finite output on " + id);
            if (i < 0) first = y.clone();
            else {
                if (!Arrays.equals(first, y)) throw new IOException("Unstable output on " + id);
                timings[i] = elapsed;
            }
        }
        Arrays.sort(timings);
        System.out.println(id + "\tmedian_ns\t" + timings[2]);
        ByteBuffer output = ByteBuffer.allocate(y.length * 4).order(ByteOrder.LITTLE_ENDIAN);
        output.asFloatBuffer().put(y);
        try (FileOutputStream stream = new FileOutputStream(new File(dest, id + ".f32"))) {
            stream.write(output.array());
        }
        try (FileWriter writer = new FileWriter(new File(dest, id + ".shape.json"))) {
            writer.write(Arrays.toString(shape));
        }
    }

    public static void main(String[] args) throws IOException {
        File root = new File(args[0]), dest = new File(args[1]);
        if (!dest.mkdirs()) throw new IOException("Results directory unavailable or stale");
        System.load(args[2]);
        boolean parallel = args.length > 3 && args[3].equals("parallel");
        if (open(new byte[]{1, 2, 3}, 1, parallel) != 0) throw new IOException("Accepted invalid audio model");
        long[] sessions = new long[4];
        try (BufferedReader reader = new BufferedReader(new FileReader(new File(root, "fixtures/manifest.tsv")))) {
            String line;
            while ((line = reader.readLine()) != null) {
                String[] item = line.split("\t");
                if (!item[2].equals("1")) throw new IOException("Expected a single input per probe");
                int kind;
                switch (item[1]) {
                    case "mnv4_audio.onnx": kind = 1; break;
                    case "text_encoder.onnx": kind = 2; break;
                    case "universal_semantic_head.onnx": kind = 3; break;
                    default: throw new IOException("Unknown model " + item[1]);
                }
                if (sessions[kind] == 0) {
                    byte[] bytes = read(new File(root, "models/" + item[1]));
                    long start = System.nanoTime();
                    sessions[kind] = open(bytes, kind, parallel);
                    System.out.println(item[1] + "\tload_ns\t" + (System.nanoTime() - start));
                    if (sessions[kind] == 0) throw new IOException("Cannot open " + item[1]);
                }
                String[] input = reader.readLine().split("\t");
                run(sessions[kind], kind, item[0], new File(root, "fixtures/" + input[3]), dest);
            }
        } finally {
            for (long session : sessions) if (session != 0) close(session);
        }
    }
}
