#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreImage/CoreImage.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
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
    const char *meta_line;
    size_t omitted_after_count;
} TermxContextTweetSpec;

typedef struct {
    const TermxContextTweetSpec *ancestors;
    size_t ancestor_count;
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

static void drawAvatarOrFallback(
    NSBitmapImageRep *rep,
    NSString *authorName,
    NSRect ovalRect,
    uint32_t startRgb,
    uint32_t endRgb
) {
    if (rep) {
        drawCircularAvatar(rep, ovalRect);
        return;
    }
    NSBezierPath *avatarCircle = [NSBezierPath bezierPathWithOvalInRect:ovalRect];
    NSGradient *avatarGrad = [[NSGradient alloc] initWithStartingColor:rgbaHex(startRgb, 1.0)
                                                           endingColor:rgbaHex(endRgb, 1.0)];
    [avatarGrad drawInBezierPath:avatarCircle angle:-45.0];

    NSString *safeName = (authorName && authorName.length > 0) ? authorName : @"X";
    NSRange firstCluster = [safeName rangeOfComposedCharacterSequenceAtIndex:0];
    NSString *initial = [[safeName substringWithRange:firstCluster] uppercaseString];
    NSAttributedString *initAttr = makeStyledText(initial, 19.0, NSFontWeightBold, [NSColor whiteColor], 0.0, NSLineBreakByClipping);
    NSSize initSize = [initAttr size];
    NSPoint initPt = NSMakePoint(
        round(ovalRect.origin.x + (ovalRect.size.width - initSize.width) * 0.5),
        round(ovalRect.origin.y + (ovalRect.size.height - initSize.height) * 0.5)
    );
    [initAttr drawAtPoint:initPt];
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
    CGFloat totalH,
    bool alignLeftSingle
) {
    NSUInteger count = reps.count;
    if (count == 0) return;
    CGFloat gap = 6.0;
    CGFloat rad = 11.0;

    if (count == 1) {
        NSSize fitSz = computeSingleImageFitSize(reps[0], width, height);
        CGFloat singleX = alignLeftSingle ? x : (x + round((width - fitSz.width) * 0.5));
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

static void drawThreadSpineLine(CGFloat centerX, CGFloat topY, CGFloat bottomY, CGFloat totalH) {
    if (bottomY <= topY + 2.0) return;
    NSBezierPath *line = [NSBezierPath bezierPath];
    [line moveToPoint:NSMakePoint(centerX, totalH - topY)];
    [line lineToPoint:NSMakePoint(centerX, totalH - bottomY)];
    line.lineWidth = 2.4;
    line.lineCapStyle = NSLineCapStyleRound;
    [rgbaHex(0x3B5175, 0.92) setStroke];
    [line stroke];
}

@interface TermxPreparedQuote : NSObject
@property (nonatomic, copy) NSString *authorName;
@property (nonatomic, copy) NSString *authorHandle;
@property (nonatomic, assign) bool verified;
@property (nonatomic, strong) NSBitmapImageRep *avatarRep;
@property (nonatomic, strong) NSAttributedString *trLabelAttr;
@property (nonatomic, assign) CGFloat trLabelH;
@property (nonatomic, strong) NSAttributedString *bodyAttr;
@property (nonatomic, assign) CGFloat bodyH;
@property (nonatomic, copy) NSString *sensitiveText;
@property (nonatomic, strong) NSBitmapImageRep *mediaRep;
@property (nonatomic, assign) NSSize mediaSz;
@property (nonatomic, assign) CGFloat mediaH;
@property (nonatomic, assign) CGFloat pad;
@property (nonatomic, assign) CGFloat boxW;
@property (nonatomic, assign) CGFloat boxH;
@end

@implementation TermxPreparedQuote
@end

static TermxPreparedQuote *prepareQuotedBox(
    bool hasQuoted,
    const char *rawAuthorName,
    const char *rawAuthorHandle,
    bool verified,
    const char *rawAvatarPath,
    const char *rawTrLabel,
    const char *rawBodyText,
    bool isTranslation,
    const char *rawMediaPath,
    const char *rawSensitiveText,
    CGFloat boxWidth,
    CGFloat pad,
    CGFloat maxImgH
) {
    if (!hasQuoted) return nil;
    TermxPreparedQuote *q = [[TermxPreparedQuote alloc] init];
    q.pad = pad;
    q.boxW = boxWidth;
    CGFloat innerW = boxWidth - pad * 2.0;

    NSString *name = nsStr(rawAuthorName);
    q.authorName = name.length > 0 ? name : @"Unknown";
    q.authorHandle = nsStr(rawAuthorHandle);
    q.verified = verified;
    q.avatarRep = loadBitmapRep(nsStr(rawAvatarPath));

    NSString *trLabel = nsStr(rawTrLabel);
    if (trLabel.length > 0) {
        q.trLabelAttr = makeStyledText([NSString stringWithFormat:@"✦ %@", trLabel], 12.0, NSFontWeightMedium, rgbaHex(0x7DD3FC, 0.85), 2.0, NSLineBreakByTruncatingTail);
        q.trLabelH = 17.0;
    }

    NSString *body = nsStr(rawBodyText);
    if (body.length > 0) {
        NSColor *qColor = isTranslation ? rgbaHex(0xBAE6FD, 1.0) : rgbaHex(0xCBD5E1, 1.0);
        q.bodyAttr = makeStyledText(body, 14.8, NSFontWeightRegular, qColor, 4.8, NSLineBreakByWordWrapping);
        q.bodyH = measureTextHeight(q.bodyAttr, innerW);
    }

    q.sensitiveText = nsStr(rawSensitiveText);
    if (q.sensitiveText.length > 0) {
        q.mediaH = 84.0;
    } else {
        q.mediaRep = loadBitmapRep(nsStr(rawMediaPath));
        if (q.mediaRep) {
            q.mediaSz = computeSingleImageFitSize(q.mediaRep, innerW, maxImgH);
            q.mediaH = q.mediaSz.height;
        }
    }

    CGFloat h = pad + 20.0;
    if (q.trLabelH > 0) h += 6.0 + q.trLabelH;
    if (q.bodyH > 0) h += 6.0 + q.bodyH;
    if (q.mediaH > 0) h += 10.0 + q.mediaH;
    h += pad;
    q.boxH = h;
    return q;
}

static void drawPreparedQuoteBox(TermxPreparedQuote *q, CGFloat x, CGFloat topY, CGFloat totalH) {
    if (!q || q.boxH <= 0.0) return;
    NSRect qRect = flipRect(x, topY, q.boxW, q.boxH, totalH);
    NSBezierPath *qPath = [NSBezierPath bezierPathWithRoundedRect:qRect xRadius:13.0 yRadius:13.0];
    [rgbaHex(0x1D283D, 1.0) setFill];
    [qPath fill];
    qPath.lineWidth = 1.0;
    [rgbaHex(0x314363, 1.0) setStroke];
    [qPath stroke];

    CGFloat innerW = q.boxW - q.pad * 2.0;
    CGFloat qX = x + q.pad;
    CGFloat qY = topY + q.pad;

    CGFloat qTextX = qX;
    if (q.avatarRep) {
        drawCircularAvatar(q.avatarRep, flipRect(qX, qY, 20.0, 20.0, totalH));
        qTextX += 26.0;
    }

    NSAttributedString *qNameAttr = makeStyledText(q.authorName, 14.5, NSFontWeightSemibold, rgbaHex(0xF1F5F9, 1.0), 0.0, NSLineBreakByTruncatingTail);
    NSSize qNameSz = [qNameAttr size];
    CGFloat qNameW = MIN(ceil(qNameSz.width) + 2.0, innerW * 0.58);
    [qNameAttr drawWithRect:flipRect(qTextX, qY, qNameW, 20.0, totalH)
                    options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];

    CGFloat qHandleX = qTextX + qNameW + 4.0;
    if (q.verified) {
        drawVerifiedBadge(qHandleX, qY + 2.5, 14.0, totalH);
        qHandleX += 18.0;
    } else {
        qHandleX += 2.0;
    }

    if (q.authorHandle.length > 0 && qHandleX < qX + innerW - 20.0) {
        NSAttributedString *qHandleAttr = makeStyledText([NSString stringWithFormat:@"@%@", q.authorHandle], 13.5, NSFontWeightRegular, rgbaHex(0x8A99B2, 1.0), 0.0, NSLineBreakByTruncatingTail);
        [qHandleAttr drawWithRect:flipRect(qHandleX, qY + 0.5, qX + innerW - qHandleX, 19.0, totalH)
                          options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
    }
    qY += 20.0;

    if (q.trLabelAttr && q.trLabelH > 0) {
        qY += 6.0;
        [q.trLabelAttr drawWithRect:flipRect(qX, qY, innerW, q.trLabelH, totalH)
                            options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
        qY += q.trLabelH;
    }

    if (q.bodyAttr && q.bodyH > 0) {
        qY += 6.0;
        [q.bodyAttr drawWithRect:flipRect(qX, qY, innerW, q.bodyH, totalH)
                         options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
        qY += q.bodyH;
    }

    if (q.sensitiveText.length > 0 && q.mediaH > 0) {
        qY += 10.0;
        drawSensitiveWarningPanel(q.sensitiveText, qX, qY, innerW, q.mediaH, totalH);
    } else if (q.mediaRep && q.mediaH > 0) {
        qY += 10.0;
        CGFloat qImgX = qX + round((innerW - q.mediaSz.width) * 0.5);
        drawImageRounded(q.mediaRep, flipRect(qImgX, qY, q.mediaSz.width, q.mediaSz.height, totalH), 9.0, false);
    }
}

@interface TermxPreparedAncestor : NSObject
@property (nonatomic, copy) NSString *authorName;
@property (nonatomic, copy) NSString *subtitleText;
@property (nonatomic, assign) bool authorVerified;
@property (nonatomic, strong) NSBitmapImageRep *avatarRep;
@property (nonatomic, strong) NSAttributedString *trLabelAttr;
@property (nonatomic, assign) CGFloat trLabelH;
@property (nonatomic, strong) NSAttributedString *bodyAttr;
@property (nonatomic, assign) CGFloat bodyH;
@property (nonatomic, copy) NSString *sensitiveText;
@property (nonatomic, strong) NSArray<NSBitmapImageRep *> *mediaReps;
@property (nonatomic, assign) CGFloat mediaH;
@property (nonatomic, strong) TermxPreparedQuote *quote;
@property (nonatomic, strong) NSAttributedString *metaAttr;
@property (nonatomic, assign) CGFloat metaH;
@property (nonatomic, assign) size_t omittedAfterCount;
@property (nonatomic, assign) CGFloat contentStackH;
@property (nonatomic, assign) CGFloat totalAdvanceH;
@end

@implementation TermxPreparedAncestor
@end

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
        const CGFloat spineOffsetX = 56.0;
        const CGFloat ancBodyW = contentW - spineOffsetX; // 520

        // 0. Prepare optional ancestor context tweets
        NSMutableArray<TermxPreparedAncestor *> *preparedAncestors = [NSMutableArray array];
        size_t rawAncCount = (spec->ancestors && spec->ancestor_count > 0) ? spec->ancestor_count : 0;
        if (rawAncCount > 4) rawAncCount = 4;

        for (size_t i = 0; i < rawAncCount; i++) {
            const TermxContextTweetSpec *ancSpec = &spec->ancestors[i];
            TermxPreparedAncestor *anc = [[TermxPreparedAncestor alloc] init];
            NSString *aName = nsStr(ancSpec->author_name);
            anc.authorName = aName.length > 0 ? aName : @"Unknown";
            anc.authorVerified = ancSpec->author_verified;
            anc.avatarRep = loadBitmapRep(nsStr(ancSpec->author_avatar_path));
            anc.omittedAfterCount = ancSpec->omitted_after_count;

            NSString *aHandle = nsStr(ancSpec->author_handle);
            NSString *aReplyTo = nsStr(ancSpec->reply_to);
            NSMutableArray<NSString *> *subParts = [NSMutableArray array];
            if (aHandle.length > 0) {
                [subParts addObject:[NSString stringWithFormat:@"@%@", aHandle]];
            }
            if (i > 0 && aReplyTo.length > 0) {
                [subParts addObject:[NSString stringWithFormat:@"回复 @%@", aReplyTo]];
            }
            anc.subtitleText = [subParts componentsJoinedByString:@"  ·  "];

            NSString *aTrLabel = nsStr(ancSpec->translation_label);
            if (aTrLabel.length > 0) {
                anc.trLabelAttr = makeStyledText([NSString stringWithFormat:@"✦ %@", aTrLabel], 12.5, NSFontWeightMedium, rgbaHex(0x7DD3FC, 0.85), 2.0, NSLineBreakByTruncatingTail);
                anc.trLabelH = 18.0;
            }

            NSString *aBody = nsStr(ancSpec->body_text);
            if (aBody.length > 0) {
                NSColor *aBodyColor = ancSpec->is_translation ? rgbaHex(0xBAE6FD, 1.0) : rgbaHex(0xE2E8F0, 1.0);
                anc.bodyAttr = makeStyledText(aBody, 16.0, NSFontWeightRegular, aBodyColor, 5.5, NSLineBreakByWordWrapping);
                anc.bodyH = measureTextHeight(anc.bodyAttr, ancBodyW);
            }

            anc.sensitiveText = nsStr(ancSpec->sensitive_warning_text);
            NSMutableArray<NSBitmapImageRep *> *aReps = [NSMutableArray array];
            size_t aMaxMedia = ancSpec->media_count > 4 ? 4 : ancSpec->media_count;
            for (size_t m = 0; m < aMaxMedia; m++) {
                NSBitmapImageRep *r = loadBitmapRep(nsStr(ancSpec->media_paths[m]));
                if (r) [aReps addObject:r];
            }
            anc.mediaReps = aReps;

            if (anc.sensitiveText.length > 0) {
                anc.mediaH = 90.0;
            } else if (aReps.count == 1) {
                NSSize fitSz = computeSingleImageFitSize(aReps[0], ancBodyW, 680.0);
                anc.mediaH = fitSz.height;
            } else if (aReps.count == 2) {
                anc.mediaH = 216.0;
            } else if (aReps.count == 3) {
                anc.mediaH = 256.0;
            } else if (aReps.count >= 4) {
                anc.mediaH = 296.0;
            }

            anc.quote = prepareQuotedBox(
                ancSpec->has_quoted,
                ancSpec->quoted_author_name,
                ancSpec->quoted_author_handle,
                ancSpec->quoted_verified,
                ancSpec->quoted_avatar_path,
                ancSpec->quoted_translation_label,
                ancSpec->quoted_body_text,
                ancSpec->quoted_is_translation,
                ancSpec->quoted_media_path,
                ancSpec->quoted_sensitive_warning_text,
                ancBodyW,
                14.0,
                540.0
            );

            NSString *aMeta = nsStr(ancSpec->meta_line);
            if (aMeta.length > 0) {
                anc.metaAttr = makeStyledText(aMeta, 12.5, NSFontWeightRegular, rgbaHex(0x64748B, 1.0), 2.5, NSLineBreakByWordWrapping);
                anc.metaH = measureTextHeight(anc.metaAttr, ancBodyW);
            }

            CGFloat stackH = 45.0; // header block aligned with 44pt circular avatar
            if (anc.trLabelH > 0) stackH += 8.0 + anc.trLabelH;
            if (anc.bodyH > 0) stackH += (anc.trLabelH > 0 ? 5.0 : 8.0) + anc.bodyH;
            if (anc.mediaH > 0) stackH += 10.0 + anc.mediaH;
            if (anc.quote && anc.quote.boxH > 0) stackH += 10.0 + anc.quote.boxH;
            if (anc.metaH > 0) stackH += 10.0 + anc.metaH;
            stackH = MAX(stackH, 54.0);
            anc.contentStackH = stackH;

            CGFloat advanceH = stackH + 20.0;
            if (anc.omittedAfterCount > 0) {
                advanceH += 30.0;
            }
            anc.totalAdvanceH = advanceH;
            [preparedAncestors addObject:anc];
        }

        const bool hasAncestors = preparedAncestors.count > 0;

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

        // Top banners are only drawn above the header when there are NO ancestor spine lines above;
        // when `hasAncestors` is true, reply/repost badges join the handle subtitle so the left avatar spine connects cleanly.
        NSAttributedString *repostAttr = (!hasAncestors && repostedBy.length > 0)
            ? makeStyledText([NSString stringWithFormat:@"↻ %@ 转推", repostedBy], 13.0, NSFontWeightMedium, rgbaHex(0x8A99B2, 1.0), 2.0, NSLineBreakByTruncatingTail)
            : nil;
        NSAttributedString *replyAttr = (!hasAncestors && replyTo.length > 0)
            ? makeStyledText([NSString stringWithFormat:@"↳ 回复 @%@", replyTo], 13.0, NSFontWeightMedium, rgbaHex(0x8A99B2, 1.0), 2.0, NSLineBreakByTruncatingTail)
            : nil;

        NSAttributedString *trLabelAttr = trLabel.length > 0
            ? makeStyledText([NSString stringWithFormat:@"✦ %@", trLabel], 13.0, NSFontWeightMedium, rgbaHex(0x7DD3FC, 0.88), 2.0, NSLineBreakByTruncatingTail)
            : nil;

        NSColor *bodyColor = spec->is_translation ? rgbaHex(0xCFFAFE, 1.0) : rgbaHex(0xF1F5F9, 1.0);
        NSAttributedString *bodyAttr = bodyText.length > 0
            ? makeStyledText(bodyText, 17.0, NSFontWeightRegular, bodyColor, 6.5, NSLineBreakByWordWrapping)
            : nil;

        // Measure total card height
        CGFloat cursorY = innerPad;
        for (TermxPreparedAncestor *anc in preparedAncestors) {
            cursorY += anc.totalAdvanceH;
        }

        CGFloat repostH = repostAttr ? 18.0 : 0.0;
        if (repostH > 0) cursorY += repostH + 6.0;
        CGFloat replyH = replyAttr ? 18.0 : 0.0;
        if (replyH > 0) cursorY += replyH + 6.0;

        // Focal author header block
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

        TermxPreparedQuote *focalQuote = prepareQuotedBox(
            spec->has_quoted,
            spec->quoted_author_name,
            spec->quoted_author_handle,
            spec->quoted_verified,
            spec->quoted_avatar_path,
            spec->quoted_translation_label,
            spec->quoted_body_text,
            spec->quoted_is_translation,
            spec->quoted_media_path,
            spec->quoted_sensitive_warning_text,
            contentW,
            16.0,
            680.0
        );
        if (focalQuote && focalQuote.boxH > 0) {
            cursorY += focalQuote.boxH + 14.0;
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
        const CGFloat spineCenterX = drawX + 22.0;

        NSAttributedString *brandMark = makeStyledText(@"𝕏", 20.0, NSFontWeightBold, rgbaHex(0x526484, 1.0), 0.0, NSLineBreakByClipping);
        NSSize brandSz = [brandMark size];

        // 2b. Render Ancestor Context Chain + Connecting Thread Spine
        for (NSUInteger idx = 0; idx < preparedAncestors.count; idx++) {
            TermxPreparedAncestor *anc = preparedAncestors[idx];
            CGFloat ancTopY = drawY;
            CGFloat nextTopY = ancTopY + anc.totalAdvanceH;

            // Ancestor 44pt circular avatar
            NSRect ancAvatarRect = flipRect(drawX, ancTopY + 1.0, 44.0, 44.0, totalH);
            drawAvatarOrFallback(anc.avatarRep, anc.authorName, ancAvatarRect, 0x3B82F6, 0x6366F1);

            // Top-right X brand mark on the very first tweet of the card
            if (idx == 0) {
                [brandMark drawWithRect:flipRect(drawX + contentW - brandSz.width, ancTopY + 2.0, brandSz.width + 2.0, 26.0, totalH)
                                options:NSStringDrawingUsesLineFragmentOrigin];
            }

            // Right indented column (drawX + 56.0, width 520.0)
            CGFloat rightX = drawX + spineOffsetX;
            CGFloat maxAncNameW = ancBodyW - (idx == 0 ? 52.0 : 22.0);
            NSAttributedString *aNameAttr = makeStyledText(anc.authorName, 16.5, NSFontWeightBold, rgbaHex(0xF1F5F9, 1.0), 0.0, NSLineBreakByTruncatingTail);
            NSSize aNameSz = [aNameAttr size];
            CGFloat actualAncNameW = MIN(ceil(aNameSz.width) + 2.0, maxAncNameW);
            [aNameAttr drawWithRect:flipRect(rightX, ancTopY + 1.0, actualAncNameW, 22.0, totalH)
                            options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];

            if (anc.authorVerified) {
                drawVerifiedBadge(rightX + actualAncNameW + 4.0, ancTopY + 4.0, 15.5, totalH);
            }

            if (anc.subtitleText.length > 0) {
                NSAttributedString *aSubAttr = makeStyledText(anc.subtitleText, 13.5, NSFontWeightRegular, rgbaHex(0x8A99B2, 1.0), 0.0, NSLineBreakByTruncatingTail);
                [aSubAttr drawWithRect:flipRect(rightX, ancTopY + 24.5, ancBodyW, 18.5, totalH)
                               options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
            }

            CGFloat curRightY = ancTopY + 45.0;
            if (anc.trLabelAttr && anc.trLabelH > 0) {
                curRightY += 8.0;
                [anc.trLabelAttr drawWithRect:flipRect(rightX, curRightY, ancBodyW, anc.trLabelH, totalH)
                                      options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
                curRightY += anc.trLabelH;
            }
            if (anc.bodyAttr && anc.bodyH > 0) {
                curRightY += (anc.trLabelH > 0 ? 5.0 : 8.0);
                [anc.bodyAttr drawWithRect:flipRect(rightX, curRightY, ancBodyW, anc.bodyH, totalH)
                                   options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
                curRightY += anc.bodyH;
            }
            if (anc.mediaH > 0) {
                curRightY += 10.0;
                if (anc.sensitiveText.length > 0) {
                    drawSensitiveWarningPanel(anc.sensitiveText, rightX, curRightY, ancBodyW, anc.mediaH, totalH);
                } else {
                    drawMediaGrid(anc.mediaReps, rightX, curRightY, ancBodyW, anc.mediaH, totalH, true);
                }
                curRightY += anc.mediaH;
            }
            if (anc.quote && anc.quote.boxH > 0) {
                curRightY += 10.0;
                drawPreparedQuoteBox(anc.quote, rightX, curRightY, totalH);
                curRightY += anc.quote.boxH;
            }
            if (anc.metaAttr && anc.metaH > 0) {
                curRightY += 10.0;
                [anc.metaAttr drawWithRect:flipRect(rightX, curRightY, ancBodyW, anc.metaH, totalH)
                                   options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
            }

            // Left vertical conversation connector line down to the next avatar
            CGFloat spineStart = ancTopY + 45.0 + 6.0;
            CGFloat spineEnd = nextTopY + 1.0 - 6.0;
            if (anc.omittedAfterCount > 0) {
                CGFloat bandTop = nextTopY - 38.0;
                CGFloat bandBottom = nextTopY - 12.0;
                drawThreadSpineLine(spineCenterX, spineStart, bandTop - 3.0, totalH);
                for (int dotIdx = 0; dotIdx < 3; dotIdx++) {
                    CGFloat dotTopY = bandTop + 3.0 + dotIdx * 7.5;
                    NSRect dotRect = flipRect(spineCenterX - 1.8, dotTopY, 3.6, 3.6, totalH);
                    NSBezierPath *dot = [NSBezierPath bezierPathWithOvalInRect:dotRect];
                    [rgbaHex(0x526B94, 0.95) setFill];
                    [dot fill];
                }
                NSString *omitText = [NSString stringWithFormat:@"省略中间 %zu 条对话", anc.omittedAfterCount];
                NSAttributedString *omitAttr = makeStyledText(omitText, 12.5, NSFontWeightMedium, rgbaHex(0x7C90B0, 0.92), 0.0, NSLineBreakByTruncatingTail);
                [omitAttr drawWithRect:flipRect(rightX, bandTop + 4.0, ancBodyW, 18.0, totalH)
                               options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];
                drawThreadSpineLine(spineCenterX, bandBottom + 3.0, spineEnd, totalH);
            } else {
                drawThreadSpineLine(spineCenterX, spineStart, spineEnd, totalH);
            }

            drawY = nextTopY;
        }

        // 3. Focal Tweet Header & Content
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

        NSRect avatarRect = flipRect(drawX, drawY + 1.0, 44.0, 44.0, totalH);
        NSBitmapImageRep *authorAvatarRep = loadBitmapRep(nsStr(spec->author_avatar_path));
        drawAvatarOrFallback(authorAvatarRep, authorName, avatarRect, 0x2563EB, 0x0EA5E9);

        CGFloat nameX = drawX + spineOffsetX;
        CGFloat maxNameW = contentW - spineOffsetX - (hasAncestors ? 22.0 : 52.0);
        NSAttributedString *nameAttr = makeStyledText(authorName, 17.5, NSFontWeightBold, rgbaHex(0xF8FAFC, 1.0), 0.0, NSLineBreakByTruncatingTail);
        NSSize nameSize = [nameAttr size];
        CGFloat actualNameW = MIN(ceil(nameSize.width) + 2.0, maxNameW);
        [nameAttr drawWithRect:flipRect(nameX, drawY + 1.0, actualNameW, 23.0, totalH)
                       options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];

        if (spec->author_verified) {
            drawVerifiedBadge(nameX + actualNameW + 4.0, drawY + 4.5, 16.0, totalH);
        }

        NSMutableArray<NSString *> *focalSubParts = [NSMutableArray array];
        if (authorHandle.length > 0) {
            [focalSubParts addObject:[NSString stringWithFormat:@"@%@", authorHandle]];
        }
        if (hasAncestors && replyTo.length > 0) {
            [focalSubParts addObject:[NSString stringWithFormat:@"回复 @%@", replyTo]];
        }
        if (hasAncestors && repostedBy.length > 0) {
            [focalSubParts addObject:[NSString stringWithFormat:@"↻ %@ 转推", repostedBy]];
        }
        NSString *handleDisplay = [focalSubParts componentsJoinedByString:@"  ·  "];
        NSAttributedString *handleAttr = makeStyledText(handleDisplay, 14.0, NSFontWeightRegular, rgbaHex(0x8A99B2, 1.0), 0.0, NSLineBreakByTruncatingTail);
        [handleAttr drawWithRect:flipRect(nameX, drawY + 25.0, contentW - spineOffsetX, 19.0, totalH)
                         options:(NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading)];

        if (!hasAncestors) {
            [brandMark drawWithRect:flipRect(drawX + contentW - brandSz.width, drawY + 2.0, brandSz.width + 2.0, 26.0, totalH)
                            options:NSStringDrawingUsesLineFragmentOrigin];
        }

        drawY += headerH + 14.0;

        // 4. Focal Translation Label + Main Body (Full 576pt width for visual emphasis)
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

        // 5. Focal Media Grid or Sensitive Warning Panel
        if (mainMediaH > 0) {
            if (mainSensitiveText.length > 0) {
                drawSensitiveWarningPanel(mainSensitiveText, drawX, drawY, contentW, mainMediaH, totalH);
            } else {
                drawMediaGrid(mainReps, drawX, drawY, contentW, mainMediaH, totalH, false);
            }
            drawY += mainMediaH + 14.0;
        }

        // 6. Nested Quoted Tweet Card
        if (focalQuote && focalQuote.boxH > 0) {
            drawPreparedQuoteBox(focalQuote, drawX, drawY, totalH);
            drawY += focalQuote.boxH + 14.0;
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
