// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Draws the macOS app icon from the square 1024 px master the iOS app ships.
//
//   swift make-icon.swift MASTER.png OUT.png
//
// A macOS icon is not a full square: the artwork sits on a rounded plate of 824 x 824 px in the
// middle of a 1024 px canvas, with a soft shadow under it and nothing around it. An icon drawn to
// the edges looks larger than its neighbours in the Dock on macOS 14 and 15.

import AppKit
import SwiftUI

let arguments = CommandLine.arguments
guard arguments.count == 3, let master = NSImage(contentsOfFile: arguments[1]) else {
    FileHandle.standardError.write(Data("usage: make-icon.swift MASTER.png OUT.png\n".utf8))
    exit(2)
}

let canvas = 1024
let plate = CGRect(x: 100, y: 100, width: 824, height: 824)
let cornerRadius: CGFloat = 185.4

guard
    let bitmap = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: canvas, pixelsHigh: canvas, bitsPerSample: 8,
        samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
        bytesPerRow: 0, bitsPerPixel: 0),
    let context = NSGraphicsContext(bitmapImageRep: bitmap)
else {
    FileHandle.standardError.write(Data("cannot make the drawing surface\n".utf8))
    exit(1)
}
bitmap.size = NSSize(width: canvas, height: canvas)
NSGraphicsContext.current = context
let surface = context.cgContext
// The corner is the continuous curve the system uses, not a quarter circle.
let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous).path(in: plate).cgPath

// The shadow needs something opaque to fall from; the master covers it right after.
surface.saveGState()
surface.setShadow(offset: CGSize(width: 0, height: -10), blur: 20, color: CGColor(gray: 0, alpha: 0.3))
surface.addPath(shape)
surface.setFillColor(CGColor(gray: 0.13, alpha: 1))
surface.fillPath()
surface.restoreGState()

surface.addPath(shape)
surface.clip()
master.draw(in: plate, from: .zero, operation: .sourceOver, fraction: 1)
context.flushGraphics()

guard let png = bitmap.representation(using: .png, properties: [:]) else {
    FileHandle.standardError.write(Data("cannot encode the icon\n".utf8))
    exit(1)
}
do {
    try png.write(to: URL(fileURLWithPath: arguments[2]))
} catch {
    FileHandle.standardError.write(Data("cannot write \(arguments[2]): \(error)\n".utf8))
    exit(1)
}
