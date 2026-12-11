// Test reference for generic image adjustments and compositing.
import sharp from "sharp";
export function applyLinearAdjustments(image, adjustments) {
  const brightness = Math.max(-50, Math.min(50, adjustments.brightness ?? 0));
  const contrast = Math.max(-50, Math.min(100, adjustments.contrast ?? 0));
  if (brightness === 0 && contrast === 0) {
    return image;
  }
  const gain = 1 + contrast / 100;
  const offset = brightness * 2.55 + 128 * (1 - gain);
  return image.toColourspace("srgb").linear(gain, offset);
}

export async function calculateAutoLuminance(bytes) {
  const { data } = await sharp(bytes, { limitInputPixels: 60_000_000 })
    .rotate()
    .resize(512, 512, { fit: "inside", withoutEnlargement: true })
    .removeAlpha()
    .greyscale()
    .raw()
    .toBuffer({ resolveWithObject: true });
  const histogram = new Uint32Array(256);
  for (let i = 0; i < data.length; i++) {
    histogram[data[i]]++;
  }
  const percentile = (p) => {
    let total = 0;
    const threshold = data.length * p;
    for (let i = 0; i < 256; i++) {
      total += histogram[i];
      if (total >= threshold) return i;
    }
    return 255;
  };
  const low = percentile(0.01);
  const high = percentile(0.99);
  if (high - low < 8) {
    return { brightness: 0, contrast: 0 };
  }
  const gain = Math.max(0.5, Math.min(2.5, 215 / (high - low)));
  const brightness =
    Math.round(
      Math.max(-50, Math.min(50, ((127.5 - (low + high) / 2) * gain) / 2.55)) *
        10,
    ) / 10;
  const contrast =
    Math.round(Math.max(-50, Math.min(100, (gain - 1) * 100)) * 10) / 10;
  return { brightness, contrast };
}

export async function compositeGraphicWatermark(
  targetWidth,
  targetHeight,
  watermarkBytes,
  spec = {},
) {
  const scale = spec.scale ?? 0.15;
  const marginPercent = spec.marginPercent ?? 0.02;
  const position = spec.position || "bottom-right";
  const opacity =
    spec.opacity !== undefined ? Math.max(0, Math.min(1, spec.opacity)) : 0.85;
  const wmWidth = Math.min(
    targetWidth,
    Math.max(32, Math.round(targetWidth * scale)),
  );
  let wmSharp = sharp(watermarkBytes, { limitInputPixels: 60_000_000 }).resize(
    wmWidth,
    targetHeight,
    { fit: "inside", withoutEnlargement: false },
  );
  if (opacity < 1.0) {
    const { data, info } = await wmSharp
      .ensureAlpha()
      .raw()
      .toBuffer({ resolveWithObject: true });
    for (let i = 3; i < data.length; i += info.channels) {
      data[i] = Math.round(data[i] * opacity);
    }
    wmSharp = sharp(data, {
      raw: { width: info.width, height: info.height, channels: info.channels },
    });
  }
  const { data: finalWmBuffer, info: wmInfo } = await wmSharp
    .png()
    .toBuffer({ resolveWithObject: true });
  if (position === "tiled") {
    const buffer = await sharp({
      create: {
        width: targetWidth,
        height: targetHeight,
        channels: 4,
        background: { r: 0, g: 0, b: 0, alpha: 0 },
      },
    })
      .composite([{ input: finalWmBuffer, tile: true, gravity: "northwest" }])
      .png()
      .toBuffer();
    return { buffer, left: 0, top: 0 };
  }
  const marginX = Math.round(targetWidth * marginPercent);
  const marginY = Math.round(targetHeight * marginPercent);
  let left = targetWidth - wmInfo.width - marginX;
  let top = targetHeight - wmInfo.height - marginY;
  switch (position) {
    case "bottom-left":
      left = marginX;
      top = targetHeight - wmInfo.height - marginY;
      break;
    case "top-right":
      left = targetWidth - wmInfo.width - marginX;
      top = marginY;
      break;
    case "top-left":
      left = marginX;
      top = marginY;
      break;
    case "center":
      left = Math.round((targetWidth - wmInfo.width) / 2);
      top = Math.round((targetHeight - wmInfo.height) / 2);
      break;
  }
  return {
    buffer: finalWmBuffer,
    left: Math.max(0, left),
    top: Math.max(0, top),
  };
}
export function createTextWatermarkOverlaySvg(targetWidth, targetHeight, spec) {
  const opacity = spec.opacity !== undefined ? spec.opacity : 0.6;
  const fontSize = Math.max(16, Math.round(targetWidth * 0.03));
  const margin = Math.round(targetWidth * 0.02);
  let x = targetWidth - margin;
  let y = targetHeight - margin;
  let textAnchor = "end";
  if (spec.position === "bottom-left" || spec.position === "top-left") {
    x = margin;
    textAnchor = "start";
  }
  if (spec.position === "top-left" || spec.position === "top-right")
    y = margin + fontSize;
  if (spec.position === "center") {
    x = targetWidth / 2;
    y = targetHeight / 2;
    textAnchor = "middle";
  }
  const text = spec.text.replace(/&/g, "&amp;").replace(/</g, "&lt;");
  const style = `font-family="sans-serif" font-size="${fontSize}" font-weight="bold" fill="white" fill-opacity="${opacity}" stroke="black" stroke-width="1" stroke-opacity="${opacity * 0.5}"`;
  if (spec.position === "tiled") {
    const width = Math.max(80, Math.round(targetWidth * 0.35)),
      height = Math.max(40, fontSize * 4);
    return Buffer.from(
      `<svg width="${targetWidth}" height="${targetHeight}" xmlns="http://www.w3.org/2000/svg"><defs><pattern id="watermark" width="${width}" height="${height}" patternUnits="userSpaceOnUse"><text x="${margin}" y="${fontSize + margin}" ${style}>${text}</text></pattern></defs><rect width="100%" height="100%" fill="url(#watermark)"/></svg>`,
    );
  }
  const svg = `
    <svg width="${targetWidth}" height="${targetHeight}" xmlns="http://www.w3.org/2000/svg">
      <text x="${x}" y="${y}" ${style} text-anchor="${textAnchor}">
        ${text}
      </text>
    </svg>
  `;
  return Buffer.from(svg);
}

export async function referenceTransform(input) {
  let image = sharp(input.sourceBytes, {
    limitInputPixels: 60_000_000,
  }).rotate();
  let adjustments = { ...(input.adjustments ?? {}) };
  if (adjustments.autoLuminance) {
    const auto = await calculateAutoLuminance(input.sourceBytes);
    adjustments = {
      brightness: (adjustments.brightness ?? 0) + auto.brightness,
      contrast: (adjustments.contrast ?? 0) + auto.contrast,
    };
  }
  if (adjustments.brightness || adjustments.contrast)
    image = applyLinearAdjustments(image, adjustments);
  const { data, info } = await image
    .raw()
    .toBuffer({ resolveWithObject: true });
  let result = sharp(data, {
    raw: { width: info.width, height: info.height, channels: info.channels },
  });
  const layers = [];
  if (input.graphicWatermark) {
    const overlay = await compositeGraphicWatermark(
      info.width,
      info.height,
      input.watermarkBytes,
      input.graphicWatermark,
    );
    layers.push({
      input: overlay.buffer,
      left: overlay.left,
      top: overlay.top,
    });
  }
  if (input.textWatermark)
    layers.push({
      input: createTextWatermarkOverlaySvg(
        info.width,
        info.height,
        input.textWatermark,
      ),
      left: 0,
      top: 0,
    });
  if (layers.length) result = result.composite(layers);
  return { bytes: await result.png().toBuffer(), mimeType: "image/png" };
}
