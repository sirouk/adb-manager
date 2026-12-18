// Draws the ADB Manager icon (1024x1024 PNG) with CoreGraphics.
// Usage: swift scripts/make_icon.swift <output.png>

import AppKit
import CoreGraphics
import Foundation

let outPath = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "icon-1024.png"
let size = 1024
let space = CGColorSpaceCreateDeviceRGB()
guard let ctx = CGContext(
    data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
    space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
) else { fatalError("context") }

let s = CGFloat(size)
// Transparent canvas; macOS-style inset rounded square.
let inset: CGFloat = 84
let rect = CGRect(x: inset, y: inset, width: s - inset * 2, height: s - inset * 2)
let radius: CGFloat = 188
let shape = CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil)

ctx.saveGState()
ctx.addPath(shape)
ctx.clip()
// Background gradient
let bgColors = [
    CGColor(red: 0.075, green: 0.098, blue: 0.125, alpha: 1),
    CGColor(red: 0.035, green: 0.047, blue: 0.060, alpha: 1),
] as CFArray
let bg = CGGradient(colorsSpace: space, colors: bgColors, locations: [0, 1])!
ctx.drawLinearGradient(bg, start: CGPoint(x: s * 0.5, y: s), end: CGPoint(x: s * 0.5, y: 0), options: [])

// Green glow top-right
let glowColors = [
    CGColor(red: 0.24, green: 0.86, blue: 0.52, alpha: 0.34),
    CGColor(red: 0.24, green: 0.86, blue: 0.52, alpha: 0.0),
] as CFArray
let glow = CGGradient(colorsSpace: space, colors: glowColors, locations: [0, 1])!
ctx.drawRadialGradient(
    glow, startCenter: CGPoint(x: s * 0.78, y: s * 0.84), startRadius: 0,
    endCenter: CGPoint(x: s * 0.78, y: s * 0.84), endRadius: s * 0.62, options: []
)

// Subtle grid lines
ctx.setStrokeColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.035))
ctx.setLineWidth(2)
var gx: CGFloat = 140
while gx < s - 120 { ctx.move(to: CGPoint(x: gx, y: 120)); ctx.addLine(to: CGPoint(x: gx, y: s - 120)); gx += 62 }
var gy: CGFloat = 140
while gy < s - 120 { ctx.move(to: CGPoint(x: 120, y: gy)); ctx.addLine(to: CGPoint(x: s - 120, y: gy)); gy += 62 }
ctx.strokePath()
ctx.restoreGState()

// Phone outline
let phoneRect = CGRect(x: s * 0.5 - 152, y: s * 0.5 - 318, width: 304, height: 636)
let phone = CGPath(roundedRect: phoneRect, cornerWidth: 62, cornerHeight: 62, transform: nil)
ctx.addPath(phone)
ctx.setStrokeColor(CGColor(red: 0.24, green: 0.86, blue: 0.52, alpha: 0.95))
ctx.setLineWidth(26)
ctx.setLineJoin(.round)
ctx.strokePath()

// Inner soft fill
ctx.addPath(phone)
ctx.setFillColor(CGColor(red: 0.24, green: 0.86, blue: 0.52, alpha: 0.07))
ctx.fillPath()

// Terminal prompt ">" and "_" inside the phone
ctx.setStrokeColor(CGColor(red: 0.42, green: 0.95, blue: 0.62, alpha: 1))
ctx.setLineWidth(26)
ctx.setLineCap(.round)
ctx.setLineJoin(.round)
let cx = s * 0.5
let my = s * 0.5
ctx.move(to: CGPoint(x: cx - 96, y: my + 66))
ctx.addLine(to: CGPoint(x: cx - 24, y: my))
ctx.addLine(to: CGPoint(x: cx - 96, y: my - 66))
ctx.strokePath()
ctx.move(to: CGPoint(x: cx + 8, y: my - 70))
ctx.addLine(to: CGPoint(x: cx + 96, y: my - 70))
ctx.strokePath()

// Home indicator pill
ctx.setFillColor(CGColor(red: 0.24, green: 0.86, blue: 0.52, alpha: 0.55))
let pill = CGPath(roundedRect: CGRect(x: cx - 42, y: phoneRect.minY + 44, width: 84, height: 14), cornerWidth: 7, cornerHeight: 7, transform: nil)
ctx.addPath(pill)
ctx.fillPath()

// Rim highlight
ctx.addPath(shape)
ctx.setStrokeColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.10))
ctx.setLineWidth(6)
ctx.strokePath()

guard let image = ctx.makeImage() else { fatalError("image") }
let rep = NSBitmapImageRep(cgImage: image)
guard let png = rep.representation(using: .png, properties: [:]) else { fatalError("png") }
try png.write(to: URL(fileURLWithPath: outPath))
print("wrote \(outPath)")
