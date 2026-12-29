//! On-device text recognition (Vision framework) over window captures.

use objc2::rc::Retained;
use objc2::AllocAnyThread;
use objc2_foundation::{NSArray, NSDictionary};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel};

use crate::capture::{as_cg, Img};
use crate::ffi::CGRect;

#[derive(Debug, Clone)]
pub struct Line {
    pub text: String,
    pub confidence: f32,
    /// Pixel rectangle in the image (top-left origin).
    pub rect: CGRect,
}

/// Recognizes text lines; `accurate` trades speed for quality (fast is ~3-5x quicker).
pub fn recognize(img: &Img, accurate: bool, languages: &[String]) -> Result<Vec<Line>, String> {
    let (w, h) = (img.width() as f64, img.height() as f64);
    let request = unsafe { VNRecognizeTextRequest::init(VNRecognizeTextRequest::alloc()) };
    request.setRecognitionLevel(if accurate { VNRequestTextRecognitionLevel::Accurate } else { VNRequestTextRecognitionLevel::Fast });
    request.setUsesLanguageCorrection(accurate);
    if !languages.is_empty() {
        let langs: Vec<Retained<objc2_foundation::NSString>> = languages.iter().map(|l| objc2_foundation::NSString::from_str(l)).collect();
        let arr = NSArray::from_retained_slice(&langs);
        request.setRecognitionLanguages(&arr);
    }
    let options = NSDictionary::new();
    let handler = unsafe { VNImageRequestHandler::initWithCGImage_options(VNImageRequestHandler::alloc(), as_cg(img), &options) };
    let req: &VNRequest = &request;
    let requests = NSArray::from_slice(&[req]);
    handler.performRequests_error(&requests).map_err(|e| format!("text recognition failed: {}", e.localizedDescription()))?;
    let mut out = Vec::new();
    if let Some(results) = request.results() {
        for obs in results.iter() {
            let cands = obs.topCandidates(1);
            let Some(best) = cands.firstObject() else { continue };
            let text = best.string().to_string();
            if text.trim().is_empty() {
                continue;
            }
            let bb = unsafe { obs.boundingBox() };
            let rect = CGRect::new(bb.origin.x * w, (1.0 - bb.origin.y - bb.size.height) * h, bb.size.width * w, bb.size.height * h);
            out.push(Line { text, confidence: best.confidence(), rect });
        }
    }
    // Reading order: top to bottom, then left to right.
    out.sort_by(|a, b| {
        let ra = (a.rect.origin.y / 8.0).round();
        let rb = (b.rect.origin.y / 8.0).round();
        ra.partial_cmp(&rb).unwrap().then(a.rect.origin.x.partial_cmp(&b.rect.origin.x).unwrap())
    });
    Ok(out)
}
