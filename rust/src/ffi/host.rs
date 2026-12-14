//! # Host
//!
//! The JNI [`Host`]: every upcall the bridge makes to the app, its Java
//! `Transport` for socket I/O and its `OfflineDriver` for the store.

use std::{slice, thread, time::Duration};

use jni::{
    Env, JValue, JValueOwned,
    errors::Error,
    jni_sig, jni_str,
    objects::{JByteArray, JObject, JString},
    signature::MethodSignature,
    strings::JNIStr,
    sys::jbyte,
};

use crate::{
    client::{Host, READ_CHUNK},
    error::BridgeError,
};

/// The app as one native call reaches it.
///
/// A mutable `Env`, the Java transport it upcalls for socket I/O and the
/// store's driver.
pub struct JniHost<'a, 'local> {
    env: &'a mut Env<'local>,
    /// The Java `Transport`; [`None`] for the offline engine.
    transport: Option<&'a JObject<'local>>,
    /// The store's `OfflineDriver`, serving the offline engine's yields or
    /// a mail step asking what it holds; [`None`] outside both.
    driver: Option<&'a JObject<'local>>,
    /// What a failed serve upcall is told as: the store's answer to a
    /// mail step, or the offline engine's yield.
    serving: &'static str,
    /// The Java array every read of the call reads into, made at the
    /// first.
    chunk: Option<JByteArray<'local>>,
}

impl<'a, 'local> JniHost<'a, 'local> {
    /// The host of a call talking to a server, with the store's driver
    /// when a mail step asks what it holds.
    pub fn new(
        env: &'a mut Env<'local>,
        transport: &'a JObject<'local>,
        driver: Option<&'a JObject<'local>>,
    ) -> Self {
        Self {
            env,
            transport: Some(transport),
            driver,
            serving: "store held",
            chunk: None,
        }
    }

    /// The host of the offline engine, serving its yields through the
    /// store's driver alone.
    pub fn offline(env: &'a mut Env<'local>, driver: &'a JObject<'local>) -> Self {
        Self {
            env,
            transport: None,
            driver: Some(driver),
            serving: "offline driver serve",
            chunk: None,
        }
    }

    /// The Java transport, failing for a host without one.
    fn transport(&self) -> Result<&'a JObject<'local>, BridgeError> {
        self.transport
            .ok_or_else(|| "No transport to reach the server through".into())
    }

    /// One bookkeeping upcall taking the URL alone, none of whose
    /// failures is the caller's: logged, its exception cleared.
    fn upcall<'sig, 'args, N, S>(
        &mut self,
        url: &str,
        name: N,
        sig: S,
    ) -> Option<JValueOwned<'local>>
    where
        N: AsRef<JNIStr>,
        S: AsRef<MethodSignature<'sig, 'args>>,
    {
        let transport = match self.transport() {
            Ok(transport) => transport,
            Err(err) => {
                log::warn!("{}", err.message);
                return None;
            }
        };
        let called = self.env.new_string(url).and_then(|url| {
            self.env
                .call_method(transport, name, sig, &[JValue::Object(&url)])
        });
        match called {
            Ok(value) => Some(value),
            Err(err) => {
                let failed = clear_and_fail(self.env, "transport upcall", err);
                log::warn!("{failed}");
                None
            }
        }
    }
}

impl Host for JniHost<'_, '_> {
    /// Reads into the call's one Java array, at most [`READ_CHUNK`] octets
    /// and `into`'s length, then copies them once into `into`.
    fn read(&mut self, url: &str, into: &mut [u8]) -> Result<usize, BridgeError> {
        let transport = self.transport()?;
        let max = into.len().min(READ_CHUNK);
        let chunk = match self.chunk.take() {
            Some(chunk) => chunk,
            None => JByteArray::new(self.env, READ_CHUNK).map_err(|err| err.to_string())?,
        };
        let chunk = &*self.chunk.insert(chunk);

        let jurl = self.env.new_string(url).map_err(|err| err.to_string())?;
        let read = self
            .env
            .call_method(
                transport,
                jni_str!("read"),
                jni_sig!("(Ljava/lang/String;[BI)I"),
                &[
                    JValue::Object(&jurl),
                    JValue::Object(chunk),
                    JValue::Int(max as i32),
                ],
            )
            .map_err(|err| clear_and_fail(self.env, "transport read", err))?
            .i()
            .map_err(|err| err.to_string())?;
        let n = usize::try_from(read)
            .ok()
            .filter(|n| *n <= max)
            .ok_or_else(|| format!("Transport read {read} octets where {max} were asked"))?;

        // SAFETY: `jbyte` is `i8`, laid out as `u8`; `n` is within `into`.
        let bytes = unsafe { slice::from_raw_parts_mut(into.as_mut_ptr().cast::<jbyte>(), n) };
        chunk
            .get_region(self.env, 0, bytes)
            .map_err(|err| err.to_string())?;

        Ok(n)
    }

    fn write(&mut self, url: &str, bytes: &[u8]) -> Result<(), BridgeError> {
        let transport = self.transport()?;
        let url = self.env.new_string(url).map_err(|err| err.to_string())?;
        let array = self
            .env
            .byte_array_from_slice(bytes)
            .map_err(|err| err.to_string())?;

        self.env
            .call_method(
                transport,
                jni_str!("write"),
                jni_sig!("(Ljava/lang/String;[B)V"),
                &[JValue::Object(&url), JValue::Object(&array)],
            )
            .map_err(|err| clear_and_fail(self.env, "transport write", err))?;

        Ok(())
    }

    fn begin(&mut self, url: &str) -> bool {
        self.upcall(url, jni_str!("begin"), jni_sig!("(Ljava/lang/String;)Z"))
            .and_then(|value| value.z().ok())
            .unwrap_or(false)
    }

    fn settle(&mut self, url: &str) {
        self.upcall(url, jni_str!("settle"), jni_sig!("(Ljava/lang/String;)V"));
    }

    fn reset(&mut self, url: &str) {
        self.upcall(url, jni_str!("reset"), jni_sig!("(Ljava/lang/String;)V"));
    }

    fn starttls(&mut self, url: &str) -> Result<(), BridgeError> {
        let transport = self.transport()?;
        let jurl = self.env.new_string(url).map_err(|err| err.to_string())?;

        self.env
            .call_method(
                transport,
                jni_str!("starttls"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&jurl)],
            )
            .map_err(|err| clear_and_fail(self.env, "transport starttls", err))?;

        Ok(())
    }

    fn serve(&mut self, request: &str) -> Result<String, BridgeError> {
        let driver = self.driver.ok_or("No store to ask what it holds")?;
        let request = self
            .env
            .new_string(request)
            .map_err(|err| err.to_string())?;
        let value = self
            .env
            .call_method(
                driver,
                jni_str!("serve"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(&request)],
            )
            .map_err(|err| clear_and_fail(self.env, self.serving, err))?;
        let object = value.l().map_err(|err| err.to_string())?;
        let reply = unsafe { JString::from_raw(self.env, object.into_raw()) };

        reply
            .try_to_string(self.env)
            .map_err(|err| err.to_string().into())
    }

    /// Waits on the Java side, where the app's stop cuts the wait short: the
    /// background job's stop, or an interrupt of the calling thread.
    fn sleep(&mut self, delay: Duration) -> Result<(), BridgeError> {
        let Ok(transport) = self.transport() else {
            thread::sleep(delay);
            return Ok(());
        };
        let millis = i64::try_from(delay.as_millis()).unwrap_or(i64::MAX);
        let waited = self
            .env
            .call_method(
                transport,
                jni_str!("pause"),
                jni_sig!("(J)Z"),
                &[JValue::Long(millis)],
            )
            .and_then(|value| value.z());
        match waited {
            Ok(true) => Ok(()),
            Ok(false) => Err("Stopped while waiting on the server".into()),
            Err(err) => {
                let failed = clear_and_fail(self.env, "transport pause", err);
                log::warn!("{failed}");
                thread::sleep(delay);
                Ok(())
            }
        }
    }
}

/// Clears any pending Java exception, surfacing its class and message.
///
/// A bare JNI error only says "Java exception was thrown". The op is
/// capitalized so the user-facing message reads as a sentence.
fn clear_and_fail(env: &mut Env, op: &str, err: Error) -> String {
    let mut chars = op.chars();
    let op = match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    };

    match env.exception_catch() {
        Err(Error::CaughtJavaException { name, msg, .. }) => {
            format!("{op} failed: {name}: {msg}")
        }
        _ => format!("{op} failed: {err}"),
    }
}
