use crate::net::adapter::AdapterInfo;
use base64::Engine;
use jni::objects::{JClass, JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};
use std::mem::ManuallyDrop;

const NETWORK_CLASS: &str = "com.netvoro.desktop.NetVoroNetwork";

fn jni_error(env: &mut JNIEnv, error: jni::errors::Error) -> String {
    if env.exception_check().unwrap_or(false) {
        let detail = env.exception_occurred().ok().and_then(|throwable| {
            let _ = env.exception_clear();
            let value = env
                .call_method(&throwable, "toString", "()Ljava/lang/String;", &[])
                .ok()?
                .l()
                .ok()?;
            let text_obj = JString::from(value);
            let text = env.get_string(&text_obj).ok()?;
            Some(String::from(text))
        });
        return match detail {
            Some(detail) => format!("Android 网络 API 抛出异常：{detail}"),
            None => format!("Android 网络 API 抛出异常：{error}"),
        };
    }
    format!("Android JNI 调用失败：{error}")
}

/// 通过应用 ClassLoader 加载 APK 内的 Kotlin 类。
/// 后台 native 线程直接 `FindClass` 只会使用系统 ClassLoader，找不到应用类。
fn load_app_class<'local>(
    env: &mut JNIEnv<'local>,
    context: &JObject<'local>,
    name: &str,
) -> Result<JClass<'local>, String> {
    let loader = env
        .call_method(context, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
        .and_then(|value| value.l())
        .map_err(|e| jni_error(env, e))?;
    if loader.is_null() {
        return Err("无法取得 Android 应用 ClassLoader".to_string());
    }
    let name_obj: JObject = env
        .new_string(name)
        .map_err(|e| jni_error(env, e))?
        .into();
    let class_obj = env
        .call_method(
            &loader,
            "loadClass",
            "(Ljava/lang/String;)Ljava/lang/Class;",
            &[JValue::Object(&name_obj)],
        )
        .and_then(|value| value.l())
        .map_err(|e| jni_error(env, e))?;
    if class_obj.is_null() {
        return Err(format!("无法加载 Android 类 {name}"));
    }
    Ok(JClass::from(class_obj))
}

/// 从 Android 系统服务读取活动网络。JSON 反序列化目标与桌面 AdapterInfo 完全一致。
pub fn list_adapters() -> Result<Vec<AdapterInfo>, String> {
    let context = ndk_context::android_context();
    let vm = unsafe { JavaVM::from_raw(context.vm().cast()) }
        .map_err(|e| format!("无法取得 Android JavaVM：{e}"))?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|e| format!("无法附加 Android JNI 线程：{e}"))?;

    // ndk-context 持有的是全局 Activity 引用；这里只借用它创建本次调用的局部引用。
    // ManuallyDrop 避免临时包装器误删不属于它的全局引用。
    let raw_context = ManuallyDrop::new(unsafe { JObject::from_raw(context.context().cast()) });
    let local_context = env
        .new_local_ref(&*raw_context)
        .map_err(|e| jni_error(&mut env, e))?;

    let network_class = load_app_class(&mut env, &local_context, NETWORK_CLASS)?;
    let value = env
        .call_static_method(
            &network_class,
            "snapshotJson",
            "(Landroid/content/Context;)Ljava/lang/String;",
            &[JValue::Object(&local_context)],
        )
        .map_err(|e| jni_error(&mut env, e))?
        .l()
        .map_err(|e| jni_error(&mut env, e))?;
    if value.is_null() {
        return Err("Android 网络 API 返回了 null".to_string());
    }

    let json: String = env
        .get_string(&JString::from(value))
        .map_err(|e| jni_error(&mut env, e))?
        .into();
    serde_json::from_str(&json).map_err(|e| format!("Android 网络数据格式异常：{e}"))
}

/// 将 PNG 写入 Android 相册：API 29+ 通过 MediaStore，低版本写入应用外部图片目录。
pub fn save_png_to_gallery(bytes: &[u8], file_name: &str) -> Result<String, String> {
    let context = ndk_context::android_context();
    let vm = unsafe { JavaVM::from_raw(context.vm().cast()) }
        .map_err(|e| format!("无法取得 Android JavaVM：{e}"))?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|e| format!("无法附加 Android JNI 线程：{e}"))?;

    let raw_context = ManuallyDrop::new(unsafe { JObject::from_raw(context.context().cast()) });
    let local_context = env
        .new_local_ref(&*raw_context)
        .map_err(|e| jni_error(&mut env, e))?;
    let class = load_app_class(&mut env, &local_context, NETWORK_CLASS)?;

    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let data_obj: JObject = env
        .new_string(encoded)
        .map_err(|e| jni_error(&mut env, e))?
        .into();
    let name_obj: JObject = env
        .new_string(file_name)
        .map_err(|e| jni_error(&mut env, e))?
        .into();

    let value = env
        .call_static_method(
            &class,
            "savePngToGallery",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
            &[
                JValue::Object(&local_context),
                JValue::Object(&data_obj),
                JValue::Object(&name_obj),
            ],
        )
        .map_err(|e| jni_error(&mut env, e))?
        .l()
        .map_err(|e| jni_error(&mut env, e))?;
    if value.is_null() {
        return Err("Android 相册保存返回了 null".to_string());
    }
    let text_obj = JString::from(value);
    let saved: String = env
        .get_string(&text_obj)
        .map_err(|e| jni_error(&mut env, e))?
        .into();
    Ok(saved)
}
