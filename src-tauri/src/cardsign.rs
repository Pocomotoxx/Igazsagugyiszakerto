//! Kártyás / tanúsítványos aláírás (Windows): a Windows tanúsítványtárából (a kártya vagy token
//! illesztőprogramja ide teszi a tanúsítványt) a felhasználó választ aláírót, a PIN-t a Windows
//! kéri be, és a CMS (PKCS#7) **különálló aláírás** (.p7s) a Windows CryptoAPI-jával készül.
//! A privát kulcs nem hagyja el a kártyát, az alkalmazás sem PIN-t, sem kulcsot nem lát.

use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SignerInfo {
    /// A tanúsítvány alanya (megjelenítendő név).
    pub subject: String,
    pub issuer: String,
    /// A tanúsítvány DER-kódolásának SHA-256 ujjlenyomata.
    pub cert_sha256: String,
}

#[cfg(windows)]
mod imp {
    use super::SignerInfo;
    use sha2::{Digest, Sha256};
    use windows::core::{w, PSTR};
    use windows::Win32::Security::Cryptography::UI::CryptUIDlgSelectCertificateFromStore;
    use windows::Win32::Security::Cryptography::*;

    const ENCODING: u32 = X509_ASN_ENCODING.0 | PKCS_7_ASN_ENCODING.0;

    unsafe fn name_of(ctx: *const CERT_CONTEXT, flags: u32) -> String {
        let needed = CertGetNameStringW(ctx, CERT_NAME_SIMPLE_DISPLAY_TYPE, flags, None, None);
        let mut buffer = vec![0u16; needed.max(1) as usize];
        CertGetNameStringW(ctx, CERT_NAME_SIMPLE_DISPLAY_TYPE, flags, None, Some(&mut buffer));
        String::from_utf16_lossy(&buffer).trim_end_matches('\0').to_string()
    }

    unsafe fn info_of(ctx: *const CERT_CONTEXT) -> SignerInfo {
        let encoded = std::slice::from_raw_parts((*ctx).pbCertEncoded, (*ctx).cbCertEncoded as usize);
        SignerInfo {
            subject: name_of(ctx, 0),
            issuer: name_of(ctx, CERT_NAME_ISSUER_FLAG),
            cert_sha256: hex::encode(Sha256::digest(encoded)),
        }
    }

    pub fn sign_detached(data: &[u8]) -> Result<(Vec<u8>, SignerInfo), String> {
        unsafe {
            let store = CertOpenSystemStoreW(None, w!("MY")).map_err(|e| format!("A tanúsítványtár nem nyitható meg: {e}"))?;
            let ctx = CryptUIDlgSelectCertificateFromStore(
                store,
                None,
                w!("Aláírás kártyával"),
                w!("Válaszd ki az aláíró tanúsítványt (a PIN-t a Windows kéri be)"),
                0,
                0,
                std::ptr::null(),
            );
            if ctx.is_null() {
                let _ = CertCloseStore(Some(store), 0);
                return Err("Nem választottál tanúsítványt, az aláírás megszakadt.".into());
            }
            let result = (|| -> Result<(Vec<u8>, SignerInfo), String> {
                let info = info_of(ctx);
                let mut oid = b"2.16.840.1.101.3.4.2.1\0".to_vec(); // SHA-256
                let mut cert_ptr = ctx;
                let para = CRYPT_SIGN_MESSAGE_PARA {
                    cbSize: std::mem::size_of::<CRYPT_SIGN_MESSAGE_PARA>() as u32,
                    dwMsgEncodingType: ENCODING,
                    pSigningCert: ctx,
                    HashAlgorithm: CRYPT_ALGORITHM_IDENTIFIER { pszObjId: PSTR(oid.as_mut_ptr()), Parameters: CRYPT_INTEGER_BLOB::default() },
                    cMsgCert: 1,
                    rgpMsgCert: &mut cert_ptr,
                    ..Default::default()
                };
                let pointers = [data.as_ptr()];
                let sizes = [data.len() as u32];
                let mut size = 0u32;
                CryptSignMessage(&para, true, 1, Some(pointers.as_ptr()), sizes.as_ptr(), None, &mut size)
                    .map_err(|e| format!("Az aláírás nem készíthető el: {e}"))?;
                let mut blob = vec![0u8; size as usize];
                CryptSignMessage(&para, true, 1, Some(pointers.as_ptr()), sizes.as_ptr(), Some(blob.as_mut_ptr()), &mut size)
                    .map_err(|e| format!("Az aláírás nem készíthető el (PIN megadva? kártya bent van?): {e}"))?;
                blob.truncate(size as usize);
                Ok((blob, info))
            })();
            let _ = CertFreeCertificateContext(Some(ctx));
            let _ = CertCloseStore(Some(store), 0);
            result
        }
    }

    pub fn verify_detached(data: &[u8], signature: &[u8]) -> Result<SignerInfo, String> {
        unsafe {
            let para = CRYPT_VERIFY_MESSAGE_PARA {
                cbSize: std::mem::size_of::<CRYPT_VERIFY_MESSAGE_PARA>() as u32,
                dwMsgAndCertEncodingType: ENCODING,
                ..Default::default()
            };
            let pointers = [data.as_ptr()];
            let sizes = [data.len() as u32];
            let mut signer: *mut CERT_CONTEXT = std::ptr::null_mut();
            CryptVerifyDetachedMessageSignature(&para, 0, signature, 1, pointers.as_ptr(), sizes.as_ptr(), Some(&mut signer))
                .map_err(|e| format!("Az aláírás érvénytelen: {e}"))?;
            if signer.is_null() {
                return Err("Az aláíró tanúsítványa nem olvasható ki.".into());
            }
            let info = info_of(signer);
            let _ = CertFreeCertificateContext(Some(signer));
            Ok(info)
        }
    }
}

#[cfg(windows)]
pub use imp::{sign_detached, verify_detached};

#[cfg(not(windows))]
pub fn sign_detached(_data: &[u8]) -> Result<(Vec<u8>, SignerInfo), String> {
    Err("A kártyás aláírás csak Windows alatt érhető el.".to_string())
}

#[cfg(not(windows))]
pub fn verify_detached(_data: &[u8], _signature: &[u8]) -> Result<SignerInfo, String> {
    Err("Az aláírás ellenőrzése csak Windows alatt érhető el.".to_string())
}
