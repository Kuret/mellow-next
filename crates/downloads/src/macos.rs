//! Mark the download as originating on the web before it leaves staging.
use super::{Path, Result, SaveError};
use objc2::{rc::autoreleasepool, runtime::AnyObject};
use objc2_foundation::{NSDictionary, NSString, NSURL, NSURLQuarantinePropertiesKey};

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    static kLSQuarantineTypeKey: &'static NSString;
    static kLSQuarantineTypeWebDownload: &'static NSString;
    static kLSQuarantineAgentNameKey: &'static NSString;
    static kLSQuarantineDataURLKey: &'static NSString;
}

pub(super) fn quarantine(path: &Path, origin: &str) -> Result<()> {
    let path = path.to_str().ok_or(SaveError::Folder)?;
    autoreleasepool(|_| {
        let file = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path), false);
        let source = NSURL::URLWithString(&NSString::from_str(origin)).ok_or(SaveError::Changed)?;
        let agent = NSString::from_str("Mellow Next");
        // SAFETY: the Launch Services constants are immutable CFStrings
        // bridged to NSString. The retained values live through the call.
        unsafe {
            let values = NSDictionary::<NSString, AnyObject>::from_slices(
                &[
                    kLSQuarantineTypeKey,
                    kLSQuarantineAgentNameKey,
                    kLSQuarantineDataURLKey,
                ],
                &[kLSQuarantineTypeWebDownload, &agent, &source],
            );
            file.setResourceValue_forKey_error(Some(&values), NSURLQuarantinePropertiesKey)
                .map_err(|_| SaveError::Attachment)
        }
    })
}
