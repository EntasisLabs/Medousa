//! The full invite signs the Iroh route as well as the optional profile.
use super::{Grant, Secrets, json_request};
use crate::client::{ChatError, Result};
use ed25519_dalek::SigningKey;
use rand::{RngCore, rngs::OsRng};
use serde_json::{Value, json};
use url::Url;

// Compile the issuer's signature transcript verbatim, including its profile binding.
#[allow(dead_code)]
#[path = "../../../../src/pairing/crypto.rs"]
mod crypto;

fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(ChatError::Incompatible)
}

fn nonce() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    crypto::base64url_encode(&bytes)
}

fn identity(secrets: &dyn Secrets, create: bool) -> Result<SigningKey> {
    match secrets.read("identity")? {
        Some(bytes) => Ok(SigningKey::from_bytes(
            bytes
                .as_slice()
                .try_into()
                .map_err(|_| ChatError::Storage)?,
        )),
        None if create => {
            let key = SigningKey::generate(&mut OsRng);
            secrets.write("identity", &key.to_bytes())?;
            Ok(key)
        }
        None => Err(ChatError::IdentityChanged),
    }
}

fn token(response: &Value) -> Result<String> {
    let value = field(response, "sessionToken")?;
    if !value.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(ChatError::Incompatible);
    }
    Ok(value.into())
}

pub(super) async fn pair(link: &str, secrets: &dyn Secrets) -> Result<Grant> {
    let url = Url::parse(link.trim()).map_err(|_| ChatError::InvalidInvite)?;
    if url.scheme() != "medousa" || url.host_str() != Some("pair") || url.path() != "/2.0" {
        return Err(ChatError::InvalidInvite);
    }
    let param = |name: &str| {
        url.query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
            .filter(|v| !v.is_empty())
    };
    let required = |name: &str| param(name).ok_or(ChatError::InvalidInvite);
    let ticket = required("k")?;
    let device = required("d")?;
    let public_key = match param("u") {
        Some(key) => key,
        None => {
            let status: Value = json_request(&ticket, "/pair/status", None, None).await?;
            if field(&status, "deviceId")? != device {
                return Err(ChatError::InvalidInvite);
            }
            field(&status, "daemonPublicKey")?.to_owned()
        }
    };
    let key = crypto::parse_verifying_key(&public_key).map_err(|_| ChatError::InvalidInvite)?;
    if crypto::device_id_from_public_key(key.as_bytes()) != device {
        return Err(ChatError::InvalidInvite);
    }
    let qr_token = required("t")?;
    crypto::verify_qr_url_signature_v2_with_profile(
        &key,
        &required("a")?,
        &device,
        &qr_token,
        &ticket,
        param("p").as_deref(),
        &required("s")?,
    )
    .map_err(|_| ChatError::InvalidInvite)?;
    let phone = identity(secrets, true)?;
    let phone_id = crypto::device_id_from_public_key(phone.verifying_key().as_bytes());
    let init: Value = json_request(
        &ticket,
        "/pair/init",
        None,
        Some(json!({
            "qrToken": qr_token, "phoneId": phone_id, "phoneName": "Medousa iPhone",
            "publicKey": crypto::verifying_key_to_b64(&phone.verifying_key()), "role": "portal",
        })),
    )
    .await?;
    if init["status"] != "challenge" {
        return Err(ChatError::InvalidInvite);
    }
    let phone_nonce = nonce();
    let verified: Value = json_request(&ticket, "/pair/verify", None, Some(json!({
        "sessionId": field(&init,"sessionId")?, "signedNonce": crypto::sign_message(&phone,field(&init,"serverNonce")?),
        "phoneNonce": phone_nonce,
    }))).await?;
    if verified["status"] != "paired" {
        return Err(ChatError::InvalidInvite);
    }
    crypto::verify_message(&key, &phone_nonce, field(&verified, "serverSignedNonce")?)
        .map_err(|_| ChatError::InvalidInvite)?;
    Ok(Grant {
        ticket,
        device,
        public_key,
        phone_id,
        label: param("n").unwrap_or_else(|| "Workshop".into()),
        pairing_id: field(&verified, "pairingId")?.into(),
        bearer: token(&verified)?,
        expires: verified["sessionExpiresAt"].as_str().map(str::to_owned),
        authority: None,
    })
}

fn refresh_status(response: &Value, expected: &str) -> Result<()> {
    if response["status"] == expected {
        return Ok(());
    }
    Err(match response["reason"].as_str() {
        Some("invalid_pairing" | "invalid_proof") => ChatError::AuthRequired,
        Some("invalid_session") => ChatError::Offline,
        Some("rate_limited" | "busy") => ChatError::Busy,
        _ => ChatError::Incompatible,
    })
}
pub(super) async fn refresh(grant: &mut Grant, secrets: &dyn Secrets) -> Result<()> {
    let phone = identity(secrets, false)?;
    if crypto::device_id_from_public_key(phone.verifying_key().as_bytes()) != grant.phone_id {
        return Err(ChatError::IdentityChanged);
    }
    let challenge: Value = json_request(
        &grant.ticket,
        "/pair/session/challenge",
        None,
        Some(json!({"phoneId":grant.phone_id,"pairingId":grant.pairing_id})),
    )
    .await?;
    refresh_status(&challenge, "challenge")?;
    let session = field(&challenge, "sessionId")?;
    let server_nonce = field(&challenge, "serverNonce")?;
    let phone_nonce = nonce();
    let pairing = &grant.pairing_id;
    let phone_id = &grant.phone_id;
    let message = format!(
        "medousa-session-refresh-v1|{session}|{pairing}|{phone_id}|{server_nonce}|{phone_nonce}"
    );
    let response: Value = json_request(&grant.ticket, "/pair/session/refresh", None,
        Some(json!({"sessionId":session,"pairingId":pairing,"phoneId":phone_id,"phoneNonce":phone_nonce,
            "signedNonce":crypto::sign_message(&phone,&message)}))).await?;
    refresh_status(&response, "refreshed")?;
    let bearer = token(&response)?;
    let expires = field(&response, "sessionExpiresAt")?;
    let ts = chrono::DateTime::parse_from_rfc3339(expires)
        .map_err(|_| ChatError::Incompatible)?
        .timestamp();
    let issued =
        format!("medousa-session-issued-v1|{session}|{pairing}|{phone_nonce}|{bearer}|{ts}");
    let key = crypto::parse_verifying_key(&grant.public_key).map_err(|_| ChatError::Storage)?;
    crypto::verify_message(&key, &issued, field(&response, "serverSignedNonce")?)
        .map_err(|_| ChatError::IdentityChanged)?;
    grant.bearer = bearer;
    grant.expires = Some(expires.into());
    grant.persist(secrets)
}
