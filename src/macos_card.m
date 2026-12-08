#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreImage/CoreImage.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    const char *reposted_by;
    const char *reply_to;
    const char *author_name;
    const char *author_handle;
    bool author_verified;
    const char *author_avatar_path;
    const char *translation_label;
    const char *body_text;
    bool is_translation;
    const char *media_paths[4];
    size_t media_count;
    const char *sensitive_warning_text;
    bool has_quoted;
    const char *quoted_author_name;
    const char *quoted_author_handle;
    bool quoted_verified;
    const char *quoted_avatar_path;
    const char *quoted_translation_label;
    const char *quoted_body_text;
    bool quoted_is_translation;
    const char *quoted_media_path;
    const char *quoted_sensitive_warning_text;
    const char *timestamp_text;
    const char *stats_text;
    const char *footer_source;
    const char *permalink_url;
} TermxCardSpec;

static NSString *nsStr(const char *cstr) {
    if (!cstr || cstr[0] == '\0') {
        return @"";
    }
    NSString *s = [NSString stringWithUTF8String:cstr];
    return s ? s : @"";
}

static NSColor *rgbaHex(uint32_t rgb, CGFloat alpha) {
    CGFloat r = ((rgb >> 16) & 0xFF) / 255.0;
    CGFloat g = ((rgb >> 8) & 0xFF) / 255.0;
    CGFloat b = (rgb & 0xFF) / 255.0;
    return [NSColor colorWithSRGBRed:r green:g blue:b alpha:alpha];
}

static NSRect flipRect(CGFloat x, CGFloat topY, CGFloat w, CGFloat h, CGFloat totalH) {
    return NSMakeRect(x, totalH - topY - h, w, h);
}

static NSAttributedString *makeStyledText(
    NSString *text,
    CGFloat fontSize,
    NSFontWeight weight,
    NSColor *color,
    CGFloat lineSpacing,
    NSLineBreakMode breakMode
) {
    if (!text || text.length == 0) {
        return [[NSAttributedString alloc] initWithString:@""];
    }
    NSFont *font = [NSFont systemFontOfSize:fontSize weight:weight];
    NSMutableParagraphStyle *para = [[NSMutableParagraphStyle alloc] init];
    para.lineSpacing = lineSpacing;
    para.lineBreakMode = breakMode;
    NSDictionary *attrs = @{
        NSFontAttributeName: font,
        NSForegroundColorAttributeName: color,
        NSParagraphStyleAttributeName: para,
    };
    return [[NSAttributedString alloc] initWithString:text attributes:attrs];
}

static CGFloat measureTextHeight(NSAttributedString *attr, CGFloat maxWidth) {
    if (!attr || attr.length == 0) {
        return 0.0;
    }
    NSRect bound = [attr boundingRectWithSize:NSMakeSize(maxWidth, 25000.0)
                                      options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
    return ceil(bound.size.height) + 2.0;
}

static NSBitmapImageRep *loadBitmapRep(NSString *path) {
    if (!path || path.length == 0) return nil;
    NSData *data = [NSData dataWithContentsOfFile:path];
    if (!data || data.length == 0) return nil;
    NSBitmapImageRep *rep = [NSBitmapImageRep imageRepWithData:data];
    if (rep && rep.pixelsWide > 0 && rep.pixelsHigh > 0) {
        return rep;
    }
    NSImage *img = [[NSImage alloc] initWithData:data];
    if (!img) return nil;
    NSData *tiff = [img TIFFRepresentation];
    if (!tiff) return nil;
    return [NSBitmapImageRep imageRepWithData:tiff];
}

static void drawImageRounded(
    NSBitmapImageRep *rep,
    NSRect dstRect,
    CGFloat radius,
    bool aspectFill
) {
    if (!rep || rep.pixelsWide <= 0 || rep.pixelsHigh <= 0) return;
    [NSGraphicsContext saveGraphicsState];
    NSBezierPath *clipPath = [NSBezierPath bezierPathWithRoundedRect:dstRect xRadius:radius yRadius:radius];
    [rgbaHex(0x0D131F, 1.0) setFill];
    [clipPath fill];
    [clipPath addClip];

    [[NSGraphicsContext currentContext] setImageInterpolation:NSImageInterpolationHigh];

    CGFloat srcW = (CGFloat)rep.pixelsWide;
    CGFloat srcH = (CGFloat)rep.pixelsHigh;
    NSImage *img = [[NSImage alloc] initWithSize:NSMakeSize(srcW, srcH)];
    [img addRepresentation:rep];

    if (aspectFill) {
        CGFloat scale = MAX(dstRect.size.width / srcW, dstRect.size.height / srcH);
        CGFloat cropW = dstRect.size.width / scale;
        CGFloat cropH = dstRect.size.height / scale;
        CGFloat cropX = (srcW - cropW) * 0.5;
        CGFloat cropY = (srcH - cropH) * 0.5;
        [img drawInRect:dstRect
               fromRect:NSMakeRect(cropX, cropY, cropW, cropH)
              operation:NSCompositingOperationSourceOver
               fraction:1.0];
    } else {
        CGFloat scale = MIN(dstRect.size.width / srcW, dstRect.size.height / srcH);
        CGFloat fitW = srcW * scale;
        CGFloat fitH = srcH * scale;
        NSRect fitRect = NSMakeRect(
            dstRect.origin.x + (dstRect.size.width - fitW) * 0.5,
            dstRect.origin.y + (dstRect.size.height - fitH) * 0.5,
            fitW,
            fitH
        );
        [img drawInRect:fitRect
               fromRect:NSZeroRect
              operation:NSCompositingOperationSourceOver
               fraction:1.0];
    }
    [NSGraphicsContext restoreGraphicsState];

    NSBezierPath *borderPath = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(dstRect, 0.4, 0.4)
                                                               xRadius:radius
                                                               yRadius:radius];
    borderPath.lineWidth = 0.8;
    [rgbaHex(0xFFFFFF, 0.10) setStroke];
    [borderPath stroke];
}

static NSSize computeSingleImageFitSize(NSBitmapImageRep *rep, CGFloat maxW, CGFloat maxH) {
    if (!rep || rep.pixelsWide <= 0 || rep.pixelsHigh <= 0) {
        return NSZeroSize;
    }
    CGFloat srcW = (CGFloat)rep.pixelsWide;
    CGFloat srcH = (CGFloat)rep.pixelsHigh;
    CGFloat scale = maxW / srcW;
    if (srcH * scale > maxH) {
        scale = maxH / srcH;
    }
    return NSMakeSize(MAX(1.0, round(srcW * scale)), MAX(1.0, round(srcH * scale)));
}

static void drawCircularAvatar(NSBitmapImageRep *rep, NSRect ovalRect) {
    if (!rep || rep.pixelsWide <= 0 || rep.pixelsHigh <= 0) return;
    [NSGraphicsContext saveGraphicsState];
    NSBezierPath *clipCircle = [NSBezierPath bezierPathWithOvalInRect:ovalRect];
    [rgbaHex(0x1E293B, 1.0) setFill];
    [clipCircle fill];
    [clipCircle addClip];

    [[NSGraphicsContext currentContext] setImageInterpolation:NSImageInterpolationHigh];
    CGFloat srcW = (CGFloat)rep.pixelsWide;
    CGFloat srcH = (CGFloat)rep.pixelsHigh;
    NSImage *img = [[NSImage alloc] initWithSize:NSMakeSize(srcW, srcH)];
    [img addRepresentation:rep];

    CGFloat scale = MAX(ovalRect.size.width / srcW, ovalRect.size.height / srcH);
    CGFloat cropW = ovalRect.size.width / scale;
    CGFloat cropH = ovalRect.size.height / scale;
    CGFloat cropX = (srcW - cropW) * 0.5;
    CGFloat cropY = (srcH - cropH) * 0.5;
    [img drawInRect:ovalRect
           fromRect:NSMakeRect(cropX, cropY, cropW, cropH)
          operation:NSCompositingOperationSourceOver
           fraction:1.0];
    [NSGraphicsContext restoreGraphicsState];

    NSBezierPath *ring = [NSBezierPath bezierPathWithOvalInRect:NSInsetRect(ovalRect, 0.4, 0.4)];
    ring.lineWidth = 0.9;
    [rgbaHex(0xFFFFFF, 0.16) setStroke];
    [ring stroke];
}

static CGImageRef createCrispQRCodeCGImage(NSString *urlText) {
    if (!urlText || urlText.length == 0) return NULL;
    NSData *data = [urlText dataUsingEncoding:NSUTF8StringEncoding];
    if (!data || data.length == 0) return NULL;

    CIFilter *qrFilter = [CIFilter filterWithName:@"CIQRCodeGenerator"];
    if (!qrFilter) return NULL;
    [qrFilter setDefaults];
    [qrFilter setValue:data forKey:@"inputMessage"];
    [qrFilter setValue:@"M" forKey:@"inputCorrectionLevel"];
    CIImage *rawQr = qrFilter.outputImage;
    if (!rawQr) return NULL;

    // Tint modules to deep slate (#0F172A) on soft silver-white (#EBF1F8) for 100% scanner contrast
    CIFilter *colorFilter = [CIFilter filterWithName:@"CIFalseColor"];
    CIImage *coloredQr = rawQr;
    if (colorFilter) {
        [colorFilter setDefaults];
        [colorFilter setValue:rawQr forKey:kCIInputImageKey];
        [colorFilter setValue:[CIColor colorWithRed:15.0/255.0 green:23.0/255.0 blue:42.0/255.0 alpha:1.0]
                       forKey:@"inputColor0"];
        [colorFilter setValue:[CIColor colorWithRed:235.0/255.0 green:241.0/255.0 blue:248.0/255.0 alpha:1.0]
                       forKey:@"inputColor1"];
        if (colorFilter.outputImage) {
            coloredQr = colorFilter.outputImage;
        }
    }

    CIContext *ciCtx = [CIContext contextWithOptions:nil];
    if (!ciCtx) return NULL;
    return [ciCtx createCGImage:coloredQr fromRect:coloredQr.extent];
}

static void drawQRCodeBadge(CGImageRef qrImg, NSRect boxRect) {
    if (!qrImg) return;
    [NSGraphicsContext saveGraphicsState];
    NSBezierPath *bgPath = [NSBezierPath bezierPathWithRoundedRect:boxRect xRadius:8.5 yRadius:8.5];
    [rgbaHex(0xEBF1F8, 1.0) setFill];
    [bgPath fill];

    CGContextRef cg = [[NSGraphicsContext currentContext] CGContext];
    if (cg) {
        CGContextSaveGState(cg);
        CGContextSetInterpolationQuality(cg, kCGInterpolationNone);
        NSRect inner = NSInsetRect(boxRect, 4.0, 4.0);
        CGContextDrawImage(cg, NSRectToCGRect(inner), qrImg);
        CGContextRestoreGState(cg);
    }

    bgPath.lineWidth = 1.0;
    [rgbaHex(0x3B4D6B, 0.65) setStroke];
    [bgPath stroke];
    [NSGraphicsContext restoreGraphicsState];
}

static void drawVerifiedBadge(CGFloat x, CGFloat topY, CGFloat size, CGFloat totalH) {
    NSRect r = flipRect(x, topY, size, size, totalH);
    NSBezierPath *circle = [NSBezierPath bezierPathWithOvalInRect:r];
    [rgbaHex(0x1D9BF0, 1.0) setFill];
    [circle fill];

    NSBezierPath *check = [NSBezierPath bezierPath];
    CGFloat cx = r.origin.x;
    CGFloat cy = r.origin.y;
    [check moveToPoint:NSMakePoint(cx + size * 0.27, cy + size * 0.50)];
    [check lineToPoint:NSMakePoint(cx + size * 0.44, cy + size * 0.33)];
    [check lineToPoint:NSMakePoint(cx + size * 0.74, cy + size * 0.67)];
    check.lineWidth = MAX(1.5, size * 0.115);
    check.lineCapStyle = NSLineCapStyleRound;
    check.lineJoinStyle = NSLineJoinStyleRound;
    [[NSColor whiteColor] setStroke];
    [check stroke];
}

static void drawSensitiveWarningPanel(
    NSString *reasonText,
    CGFloat x,
    CGFloat topY,
    CGFloat width,
    CGFloat height,
    CGFloat totalH
) {
    NSRect panelRect = flipRect(x, topY, width, height, totalH);
    NSBezierPath *panelPath = [NSBezierPath bezierPathWithRoundedRect:panelRect xRadius:11.0 yRadius:11.0];
    [rgbaHex(0x1E2738, 1.0) setFill];
    [panelPath fill];
    panelPath.lineWidth = 1.0;
    [rgbaHex(0xF59E0B, 0.45) setStroke];
    [panelPath stroke];

    NSAttributedString *titleAttr = makeStyledText(@"内容警告", 14.5, NSFontWeightBold, rgbaHex(0xFBBF24, 1.0), 2.0, NSLineBreakByTruncatingTail);
    NSAttributedString *descAttr = makeStyledText(reasonText, 13.5, NSFontWeightRegular, rgbaHex(0xCBD5E1, 1.0), 2.0, NSLineBreakByTruncatingTail);
    CGFloat innerX = x + 20.0;
    CGFloat innerW = width - 40.0;
    CGFloat startY = topY + round((height - 42.0) * 0.5);
    [titleAttr drawWithRect:flipRect(innerX, startY, innerW, 20.0, totalH)
                    options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
    [descAttr drawWithRect:flipRect(innerX, startY + 22.0, innerW, 20.0, totalH)
                   options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
}

static void drawMediaGrid(
    NSArray<NSBitmapImageRep *> *reps,
    CGFloat x,
    CGFloat topY,
    CGFloat width,
    CGFloat height,
    CGFloat totalH
) {
    NSUInteger count = reps.count;
    if (count == 0) return;
    CGFloat gap = 6.0;
    CGFloat rad = 11.0;

    if (count == 1) {
        NSSize fitSz = computeSingleImageFitSize(reps[0], width, height);
        CGFloat singleX = x + round((width - fitSz.width) * 0.5);
        drawImageRounded(reps[0], flipRect(singleX, topY, fitSz.width, fitSz.height, totalH), rad, false);
    } else if (count == 2) {
        CGFloat colW = (width - gap) * 0.5;
        drawImageRounded(reps[0], flipRect(x, topY, colW, height, totalH), rad, true);
        drawImageRounded(reps[1], flipRect(x + colW + gap, topY, colW, height, totalH), rad, true);
    } else if (count == 3) {
        CGFloat colW = (width - gap) * 0.5;
        CGFloat rowH = (height - gap) * 0.5;
        drawImageRounded(reps[0], flipRect(x, topY, colW, height, totalH), rad, true);
        drawImageRounded(reps[1], flipRect(x + colW + gap, topY, colW, rowH, totalH), rad, true);
        drawImageRounded(reps[2], flipRect(x + colW + gap, topY + rowH + gap, colW, rowH, totalH), rad, true);
    } else {
        CGFloat colW = (width - gap) * 0.5;
        CGFloat rowH = (height - gap) * 0.5;
        drawImageRounded(reps[0], flipRect(x, topY, colW, rowH, totalH), rad, true);
        drawImageRounded(reps[1], flipRect(x + colW + gap, topY, colW, rowH, totalH), rad, true);
        drawImageRounded(reps[2], flipRect(x, topY + rowH + gap, colW, rowH, totalH), rad, true);
        drawImageRounded(reps[3], flipRect(x + colW + gap, topY + rowH + gap, colW, rowH, totalH), rad, true);
    }
}

bool termx_macos_copy_png_bytes(const uint8_t *png_ptr, size_t png_len) {
    if (!png_ptr || png_len == 0) return false;
    @autoreleasepool {
        NSData *pngData = [NSData dataWithBytes:png_ptr length:png_len];
        if (!pngData) return false;
        NSBitmapImageRep *rep = [NSBitmapImageRep imageRepWithData:pngData];
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        if (!pb) return false;
        [pb clearContents];
        BOOL okPng = [pb setData:pngData forType:NSPasteboardTypePNG];
        if (rep) {
            NSData *tiffData = [rep TIFFRepresentation];
            if (tiffData) {
                [pb setData:tiffData forType:NSPasteboardTypeTIFF];
            }
        }
        return okPng ? true : false;
    }
}

bool termx_macos_copy_image_file(const char *utf8_path, uint32_t *out_w, uint32_t *out_h) {
    if (!utf8_path) return false;
    @autoreleasepool {
        NSString *path = nsStr(utf8_path);
        NSBitmapImageRep *rep = loadBitmapRep(path);
        if (!rep) return false;
        if (out_w) *out_w = (uint32_t)rep.pixelsWide;
        if (out_h) *out_h = (uint32_t)rep.pixelsHigh;

        NSData *pngData = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        if (!pngData) return false;
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        if (!pb) return false;
        [pb clearContents];
        BOOL okPng = [pb setData:pngData forType:NSPasteboardTypePNG];
        NSData *tiffData = [rep TIFFRepresentation];
        if (tiffData) {
            [pb setData:tiffData forType:NSPasteboardTypeTIFF];
        }
        return okPng ? true : false;
    }
}

uint8_t *termx_macos_render_tweet_card_png(
    const TermxCardSpec *spec,
    size_t *out_len,
    uint32_t *out_px_w,
    uint32_t *out_px_h
) {
    if (!spec || !out_len) return NULL;
    *out_len = 0;

    @autoreleasepool {
        const CGFloat scale = 2.0;
        const CGFloat logicalW = 680.0;
        const CGFloat outerPad = 24.0;
        const CGFloat cardW = logicalW - outerPad * 2.0; // 632
        const CGFloat innerPad = 28.0;
        const CGFloat contentW = cardW - innerPad * 2.0; // 576

        NSString *repostedBy = nsStr(spec->reposted_by);
        NSString *replyTo = nsStr(spec->reply_to);
        NSString *authorName = nsStr(spec->author_name);
        if (authorName.length == 0) authorName = @"Unknown";
        NSString *authorHandle = nsStr(spec->author_handle);
        NSString *trLabel = nsStr(spec->translation_label);
        NSString *bodyText = nsStr(spec->body_text);
        NSString *mainSensitiveText = nsStr(spec->sensitive_warning_text);
        NSString *timestampText = nsStr(spec->timestamp_text);
        NSString *statsText = nsStr(spec->stats_text);
        NSString *footerSource = nsStr(spec->footer_source);
        NSString *permalinkUrl = nsStr(spec->permalink_url);
        CGImageRef qrCgImage = createCrispQRCodeCGImage(permalinkUrl);

        // Load main media images
        NSMutableArray<NSBitmapImageRep *> *mainReps = [NSMutableArray array];
        size_t maxMedia = spec->media_count > 4 ? 4 : spec->media_count;
        for (size_t i = 0; i < maxMedia; i++) {
            NSBitmapImageRep *r = loadBitmapRep(nsStr(spec->media_paths[i]));
            if (r) [mainReps addObject:r];
        }

        // Styled attributed blocks
        NSAttributedString *repostAttr = repostedBy.length > 0
            ? makeStyledText([NSString stringWithFormat:@"↻ %@ 转推", repostedBy], 13.0, NSFontWeightMedium, rgbaHex(0x8A99B2, 1.0), 2.0, NSLineBreakByTruncatingTail)
            : nil;
        NSAttributedString *replyAttr = replyTo.length > 0
            ? makeStyledText([NSString stringWithFormat:@"↳ 回复 @%@", replyTo], 13.0, NSFontWeightMedium, rgbaHex(0x8A99B2, 1.0), 2.0, NSLineBreakByTruncatingTail)
            : nil;

        NSAttributedString *trLabelAttr = trLabel.length > 0
            ? makeStyledText([NSString stringWithFormat:@"✦ %@", trLabel], 13.0, NSFontWeightMedium, rgbaHex(0x7DD3FC, 0.88), 2.0, NSLineBreakByTruncatingTail)
            : nil;

        NSColor *bodyColor = spec->is_translation ? rgbaHex(0xCFFAFE, 1.0) : rgbaHex(0xF1F5F9, 1.0);
        NSAttributedString *bodyAttr = bodyText.length > 0
            ? makeStyledText(bodyText, 17.0, NSFontWeightRegular, bodyColor, 6.5, NSLineBreakByWordWrapping)
            : nil;

        // Measure main heights
        CGFloat cursorY = innerPad;
        CGFloat repostH = repostAttr ? 18.0 : 0.0;
        if (repostH > 0) cursorY += repostH + 6.0;
        CGFloat replyH = replyAttr ? 18.0 : 0.0;
        if (replyH > 0) cursorY += replyH + 6.0;

        // Author header block
        const CGFloat headerH = 46.0;
        cursorY += headerH + 14.0;

        CGFloat trLabelH = trLabelAttr ? 19.0 : 0.0;
        if (trLabelH > 0) cursorY += trLabelH + 6.0;

        CGFloat bodyH = measureTextHeight(bodyAttr, contentW);
        if (bodyH > 0) cursorY += bodyH + 14.0;

        CGFloat mainMediaH = 0.0;
        if (mainSensitiveText.length > 0) {
            mainMediaH = 96.0;
        } else if (mainReps.count == 1) {
            NSSize fitSz = computeSingleImageFitSize(mainReps[0], contentW, 1040.0);
            mainMediaH = fitSz.height;
        } else if (mainReps.count == 2) {
            mainMediaH = 240.0;
        } else if (mainReps.count == 3) {
            mainMediaH = 284.0;
        } else if (mainReps.count >= 4) {
            mainMediaH = 328.0;
        }
        if (mainMediaH > 0) cursorY += mainMediaH + 14.0;

        // Optional quoted tweet block measurement
        const CGFloat qPad = 16.0;
        const CGFloat qInnerW = contentW - qPad * 2.0;
        NSAttributedString *qTrLabelAttr = nil;
        NSAttributedString *qBodyAttr = nil;
        NSBitmapImageRep *qMediaRep = nil;
        NSString *qSensitiveText = @"";
        CGFloat qTrLabelH = 0.0;
        CGFloat qBodyH = 0.0;
        NSSize qMediaSz = NSZeroSize;
        CGFloat qMediaH = 0.0;
        CGFloat quoteBoxH = 0.0;

        if (spec->has_quoted) {
            NSString *qTrLabel = nsStr(spec->quoted_translation_label);
            NSString *qBody = nsStr(spec->quoted_body_text);
            if (qTrLabel.length > 0) {
                qTrLabelAttr = makeStyledText([NSString stringWithFormat:@"✦ %@", qTrLabel], 12.0, NSFontWeightMedium, rgbaHex(0x7DD3FC, 0.85), 2.0, NSLineBreakByTruncatingTail);
                qTrLabelH = 17.0;
            }
            if (qBody.length > 0) {
                NSColor *qColor = spec->quoted_is_translation ? rgbaHex(0xBAE6FD, 1.0) : rgbaHex(0xCBD5E1, 1.0);
                qBodyAttr = makeStyledText(qBody, 15.0, NSFontWeightRegular, qColor, 5.0, NSLineBreakByWordWrapping);
                qBodyH = measureTextHeight(qBodyAttr, qInnerW);
            }
            qSensitiveText = nsStr(spec->quoted_sensitive_warning_text);
            if (qSensitiveText.length > 0) {
                qMediaH = 84.0;
            } else {
                qMediaRep = loadBitmapRep(nsStr(spec->quoted_media_path));
                if (qMediaRep) {
                    qMediaSz = computeSingleImageFitSize(qMediaRep, qInnerW, 680.0);
                    qMediaH = qMediaSz.height;
                }
            }

            quoteBoxH = qPad + 20.0; // quoted author row
            if (qTrLabelH > 0) quoteBoxH += 6.0 + qTrLabelH;
            if (qBodyH > 0) quoteBoxH += 6.0 + qBodyH;
            if (qMediaH > 0) quoteBoxH += 10.0 + qMediaH;
            quoteBoxH += qPad;
            cursorY += quoteBoxH + 14.0;
        }

        // Footer separator + metadata + optional QR code block
        const CGFloat qrBoxSize = qrCgImage ? 62.0 : 0.0;
        CGFloat footerLeftW = qrCgImage ? (contentW - qrBoxSize - 18.0) : (contentW - 140.0);

        NSMutableArray<NSString *> *metaParts = [NSMutableArray array];
        if (timestampText.length > 0) [metaParts addObject:timestampText];
        if (statsText.length > 0) [metaParts addObject:statsText];
        NSString *metaCombined = [metaParts componentsJoinedByString:@"  ·  "];
        NSAttributedString *metaAttr = makeStyledText(metaCombined, 13.0, NSFontWeightRegular, rgbaHex(0x94A3B8, 1.0), 3.0, NSLineBreakByWordWrapping);
        CGFloat metaH = MAX(18.0, measureTextHeight(metaAttr, footerLeftW));

        CGFloat footerBlockH = metaH;
        if (qrCgImage) {
            CGFloat textStackH = metaH + 4.0 + 17.0 + 3.0 + 17.0;
            footerBlockH = MAX(qrBoxSize, textStackH);
        }

        cursorY += 4.0 + 1.0 + 14.0 + footerBlockH + 22.0;
        CGFloat cardH = ceil(cursorY);
        CGFloat totalH = cardH + outerPad * 2.0;

        NSInteger pxW = (NSInteger)round(logicalW * scale);
        NSInteger pxH = (NSInteger)round(totalH * scale);

        NSBitmapImageRep *canvas = [[NSBitmapImageRep alloc]
            initWithBitmapDataPlanes:NULL
                          pixelsWide:pxW
                          pixelsHigh:pxH
                       bitsPerSample:8
                     samplesPerPixel:4
                            hasAlpha:YES
                            isPlanar:NO
                      colorSpaceName:NSCalibratedRGBColorSpace
                         bytesPerRow:0
                        bitsPerPixel:0];
        if (!canvas) {
            if (qrCgImage) CGImageRelease(qrCgImage);
            return NULL;
        }
        [canvas setSize:NSMakeSize(logicalW, totalH)];

        NSGraphicsContext *ctx = [NSGraphicsContext graphicsContextWithBitmapImageRep:canvas];
        if (!ctx) {
            if (qrCgImage) CGImageRelease(qrCgImage);
            return NULL;
        }

        [NSGraphicsContext saveGraphicsState];
        [NSGraphicsContext setCurrentContext:ctx];

        // 1. Outer deep gradient backdrop
        NSGradient *bgGrad = [[NSGradient alloc] initWithStartingColor:rgbaHex(0x0B101C, 1.0)
                                                           endingColor:rgbaHex(0x131C2E, 1.0)];
        [bgGrad drawInRect:NSMakeRect(0, 0, logicalW, totalH) angle:-35.0];

        // 2. Main rounded card with subtle border
        NSRect cardRect = flipRect(outerPad, outerPad, cardW, cardH, totalH);
        NSBezierPath *cardPath = [NSBezierPath bezierPathWithRoundedRect:cardRect xRadius:18.0 yRadius:18.0];
        [rgbaHex(0x161F30, 1.0) setFill];
        [cardPath fill];
        cardPath.lineWidth = 1.0;
        [rgbaHex(0x2B3B59, 1.0) setStroke];
        [cardPath stroke];

        CGFloat drawX = outerPad + innerPad;
        CGFloat drawY = outerPad + innerPad;

        if (repostAttr) {
            [repostAttr drawWithRect:flipRect(drawX, drawY, contentW, repostH, totalH)
                             options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
            drawY += repostH + 6.0;
        }
        if (replyAttr) {
            [replyAttr drawWithRect:flipRect(drawX, drawY, contentW, replyH, totalH)
                            options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
            drawY += replyH + 6.0;
        }

        // 3. Author Avatar Circle (real avatar if available, else initial gradient)
        NSRect avatarRect = flipRect(drawX, drawY + 1.0, 44.0, 44.0, totalH);
        NSBitmapImageRep *authorAvatarRep = loadBitmapRep(nsStr(spec->author_avatar_path));
        if (authorAvatarRep) {
            drawCircularAvatar(authorAvatarRep, avatarRect);
        } else {
            NSBezierPath *avatarCircle = [NSBezierPath bezierPathWithOvalInRect:avatarRect];
            NSGradient *avatarGrad = [[NSGradient alloc] initWithStartingColor:rgbaHex(0x2563EB, 1.0)
                                                                   endingColor:rgbaHex(0x0EA5E9, 1.0)];
            [avatarGrad drawInBezierPath:avatarCircle angle:-45.0];

            NSRange firstCluster = [authorName rangeOfComposedCharacterSequenceAtIndex:0];
            NSString *initial = [[authorName substringWithRange:firstCluster] uppercaseString];
            NSAttributedString *initAttr = makeStyledText(initial, 19.0, NSFontWeightBold, [NSColor whiteColor], 0.0, NSLineBreakByClipping);
            NSSize initSize = [initAttr size];
            NSRect initRect = NSMakeRect(
                avatarRect.origin.x + (44.0 - initSize.width) * 0.5,
                avatarRect.origin.y + (44.0 - initSize.height) * 0.5,
                initSize.width + 2.0,
                initSize.height + 2.0
            );
            [initAttr drawInRect:initRect];
        }

        // Author Display Name + Verified Badge + Handle + X Brand Mark
        CGFloat nameX = drawX + 56.0;
        CGFloat maxNameW = contentW - 56.0 - 52.0;
        NSAttributedString *nameAttr = makeStyledText(authorName, 17.5, NSFontWeightBold, rgbaHex(0xF8FAFC, 1.0), 0.0, NSLineBreakByTruncatingTail);
        NSSize nameSize = [nameAttr size];
        CGFloat actualNameW = MIN(ceil(nameSize.width) + 2.0, maxNameW);
        [nameAttr drawWithRect:flipRect(nameX, drawY + 1.0, actualNameW, 23.0, totalH)
                       options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];

        if (spec->author_verified) {
            drawVerifiedBadge(nameX + actualNameW + 4.0, drawY + 4.5, 16.0, totalH);
        }

        NSString *handleDisplay = authorHandle.length > 0
            ? [NSString stringWithFormat:@"@%@", authorHandle]
            : @"";
        NSAttributedString *handleAttr = makeStyledText(handleDisplay, 14.0, NSFontWeightRegular, rgbaHex(0x8A99B2, 1.0), 0.0, NSLineBreakByTruncatingTail);
        [handleAttr drawWithRect:flipRect(nameX, drawY + 25.0, maxNameW, 19.0, totalH)
                         options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];

        NSAttributedString *brandMark = makeStyledText(@"𝕏", 20.0, NSFontWeightBold, rgbaHex(0x526484, 1.0), 0.0, NSLineBreakByClipping);
        NSSize brandSz = [brandMark size];
        [brandMark drawWithRect:flipRect(drawX + contentW - brandSz.width, drawY + 2.0, brandSz.width + 2.0, 26.0, totalH)
                        options:NSStringDrawingUsesLineFragmentOrigin];

        drawY += headerH + 14.0;

        // 4. Translation Label + Main Body
        if (trLabelAttr) {
            [trLabelAttr drawWithRect:flipRect(drawX, drawY, contentW, trLabelH, totalH)
                              options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
            drawY += trLabelH + 6.0;
        }

        if (bodyAttr && bodyH > 0) {
            [bodyAttr drawWithRect:flipRect(drawX, drawY, contentW, bodyH, totalH)
                           options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
            drawY += bodyH + 14.0;
        }

        // 5. Main Media Grid or Sensitive Warning Panel
        if (mainMediaH > 0) {
            if (mainSensitiveText.length > 0) {
                drawSensitiveWarningPanel(mainSensitiveText, drawX, drawY, contentW, mainMediaH, totalH);
            } else {
                drawMediaGrid(mainReps, drawX, drawY, contentW, mainMediaH, totalH);
            }
            drawY += mainMediaH + 14.0;
        }

        // 6. Nested Quoted Tweet Card
        if (spec->has_quoted && quoteBoxH > 0) {
            NSRect qRect = flipRect(drawX, drawY, contentW, quoteBoxH, totalH);
            NSBezierPath *qPath = [NSBezierPath bezierPathWithRoundedRect:qRect xRadius:13.0 yRadius:13.0];
            [rgbaHex(0x1D283D, 1.0) setFill];
            [qPath fill];
            qPath.lineWidth = 1.0;
            [rgbaHex(0x314363, 1.0) setStroke];
            [qPath stroke];

            CGFloat qX = drawX + qPad;
            CGFloat qY = drawY + qPad;

            NSString *qName = nsStr(spec->quoted_author_name);
            if (qName.length == 0) qName = @"Unknown";
            NSString *qHandle = nsStr(spec->quoted_author_handle);
            NSBitmapImageRep *qAvatarRep = loadBitmapRep(nsStr(spec->quoted_avatar_path));

            CGFloat qTextX = qX;
            if (qAvatarRep) {
                drawCircularAvatar(qAvatarRep, flipRect(qX, qY, 20.0, 20.0, totalH));
                qTextX += 26.0;
            }

            NSAttributedString *qNameAttr = makeStyledText(qName, 14.5, NSFontWeightSemibold, rgbaHex(0xF1F5F9, 1.0), 0.0, NSLineBreakByTruncatingTail);
            NSSize qNameSz = [qNameAttr size];
            CGFloat qNameW = MIN(ceil(qNameSz.width) + 2.0, qInnerW * 0.58);
            [qNameAttr drawWithRect:flipRect(qTextX, qY, qNameW, 20.0, totalH)
                            options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];

            CGFloat qHandleX = qTextX + qNameW + 4.0;
            if (spec->quoted_verified) {
                drawVerifiedBadge(qHandleX, qY + 2.5, 14.0, totalH);
                qHandleX += 18.0;
            } else {
                qHandleX += 2.0;
            }

            if (qHandle.length > 0 && qHandleX < qX + qInnerW - 20.0) {
                NSAttributedString *qHandleAttr = makeStyledText([NSString stringWithFormat:@"@%@", qHandle], 13.5, NSFontWeightRegular, rgbaHex(0x8A99B2, 1.0), 0.0, NSLineBreakByTruncatingTail);
                [qHandleAttr drawWithRect:flipRect(qHandleX, qY + 0.5, qX + qInnerW - qHandleX, 19.0, totalH)
                                  options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
            }
            qY += 20.0;

            if (qTrLabelAttr && qTrLabelH > 0) {
                qY += 6.0;
                [qTrLabelAttr drawWithRect:flipRect(qX, qY, qInnerW, qTrLabelH, totalH)
                                   options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
                qY += qTrLabelH;
            }

            if (qBodyAttr && qBodyH > 0) {
                qY += 6.0;
                [qBodyAttr drawWithRect:flipRect(qX, qY, qInnerW, qBodyH, totalH)
                                options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
                qY += qBodyH;
            }

            if (qSensitiveText.length > 0 && qMediaH > 0) {
                qY += 10.0;
                drawSensitiveWarningPanel(qSensitiveText, qX, qY, qInnerW, qMediaH, totalH);
            } else if (qMediaRep && qMediaH > 0) {
                qY += 10.0;
                CGFloat qImgX = qX + round((qInnerW - qMediaSz.width) * 0.5);
                drawImageRounded(qMediaRep, flipRect(qImgX, qY, qMediaSz.width, qMediaSz.height, totalH), 9.0, false);
            }

            drawY += quoteBoxH + 14.0;
        }

        // 7. Footer Divider & Timestamp / Stats / QR Code
        drawY += 4.0;
        NSRect lineRect = flipRect(drawX, drawY, contentW, 1.0, totalH);
        [rgbaHex(0x26354F, 1.0) setFill];
        NSRectFill(lineRect);
        drawY += 14.0;

        if (qrCgImage) {
            CGFloat textStackH = metaH + 4.0 + 17.0 + 3.0 + 17.0;
            CGFloat leftStartY = drawY + MAX(0.0, round((footerBlockH - textStackH) * 0.5));
            CGFloat curLeftY = leftStartY;

            if (metaAttr.length > 0) {
                [metaAttr drawWithRect:flipRect(drawX, curLeftY, footerLeftW, metaH, totalH)
                               options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
            }
            curLeftY += metaH + 4.0;

            NSString *displayLink = [permalinkUrl hasPrefix:@"https://"]
                ? [permalinkUrl substringFromIndex:8]
                : (footerSource.length > 0 ? footerSource : permalinkUrl);
            NSAttributedString *linkAttr = makeStyledText(displayLink, 12.5, NSFontWeightMedium, rgbaHex(0x64748B, 1.0), 0.0, NSLineBreakByTruncatingMiddle);
            [linkAttr drawWithRect:flipRect(drawX, curLeftY, footerLeftW, 17.0, totalH)
                           options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
            curLeftY += 17.0 + 3.0;

            NSAttributedString *scanHintAttr = makeStyledText(@"扫码跳转 X 查看原帖与完整评论 ↗", 12.0, NSFontWeightMedium, rgbaHex(0x7DD3FC, 0.80), 0.0, NSLineBreakByTruncatingTail);
            [scanHintAttr drawWithRect:flipRect(drawX, curLeftY, footerLeftW, 17.0, totalH)
                               options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];

            CGFloat qrTopY = drawY + MAX(0.0, round((footerBlockH - qrBoxSize) * 0.5));
            NSRect qrRect = flipRect(drawX + contentW - qrBoxSize, qrTopY, qrBoxSize, qrBoxSize, totalH);
            drawQRCodeBadge(qrCgImage, qrRect);
            CGImageRelease(qrCgImage);
            qrCgImage = NULL;
        } else {
            if (metaAttr.length > 0) {
                [metaAttr drawWithRect:flipRect(drawX, drawY, footerLeftW, metaH, totalH)
                               options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
            }
            if (footerSource.length > 0) {
                NSAttributedString *srcAttr = makeStyledText(footerSource, 12.5, NSFontWeightMedium, rgbaHex(0x5E7291, 1.0), 0.0, NSLineBreakByTruncatingHead);
                NSSize srcSz = [srcAttr size];
                CGFloat sw = MIN(ceil(srcSz.width) + 2.0, 145.0);
                [srcAttr drawWithRect:flipRect(drawX + contentW - sw, drawY + 0.5, sw, 18.0, totalH)
                              options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
            }
        }

        [NSGraphicsContext restoreGraphicsState];

        NSData *pngData = [canvas representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        if (!pngData || pngData.length == 0) return NULL;

        uint8_t *buf = (uint8_t *)malloc(pngData.length);
        if (!buf) return NULL;
        memcpy(buf, pngData.bytes, pngData.length);
        *out_len = pngData.length;
        if (out_px_w) *out_px_w = (uint32_t)pxW;
        if (out_px_h) *out_px_h = (uint32_t)pxH;
        return buf;
    }
}

void termx_macos_free_buf(uint8_t *ptr) {
    if (ptr) {
        free(ptr);
    }
}

char *termx_macos_decode_qr_from_png(const uint8_t *png_ptr, size_t png_len) {
    if (!png_ptr || png_len == 0) return NULL;
    @autoreleasepool {
        NSData *data = [NSData dataWithBytes:png_ptr length:png_len];
        CIImage *ciImg = [CIImage imageWithData:data];
        if (!ciImg) return NULL;
        CIDetector *detector = [CIDetector detectorOfType:CIDetectorTypeQRCode
                                                  context:nil
                                                  options:@{CIDetectorAccuracy: CIDetectorAccuracyHigh}];
        NSArray<CIFeature *> *features = [detector featuresInImage:ciImg];
        for (CIFeature *feat in features) {
            if ([feat isKindOfClass:[CIQRCodeFeature class]]) {
                NSString *msg = ((CIQRCodeFeature *)feat).messageString;
                if (msg && msg.length > 0) {
                    const char *utf8 = [msg UTF8String];
                    if (utf8) {
                        return strdup(utf8);
                    }
                }
            }
        }
        return NULL;
    }
}
