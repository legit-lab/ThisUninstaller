use windows::core::{Interface, RuntimeName, HSTRING};
use windows::Data::Xml::Dom::{XmlDocument, XmlLoadSettings};
use windows::Win32::System::WinRT::{
    RoActivateInstance, RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED,
};

pub(crate) struct WinRtScope {
    initialized: bool,
}

impl WinRtScope {
    pub(crate) fn enter() -> Self {
        let initialized = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok();
        Self { initialized }
    }
}

impl Drop for WinRtScope {
    fn drop(&mut self) {
        if self.initialized {
            unsafe { RoUninitialize() };
        }
    }
}

// Inventory and subsequent scans can run in different WinRT lifetimes. Avoid retaining
// an activation factory across the last RoUninitialize on a worker thread.
pub(crate) fn activate<T: Interface + RuntimeName>() -> windows::core::Result<T> {
    unsafe { RoActivateInstance(&HSTRING::from(T::NAME)) }?.cast()
}

pub(crate) fn load_xml(xml: &str) -> windows::core::Result<XmlDocument> {
    let doc = activate::<XmlDocument>()?;
    let settings = activate::<XmlLoadSettings>()?;
    settings.SetProhibitDtd(true)?;
    settings.SetResolveExternals(false)?;
    doc.LoadXmlWithSettings(
        &HSTRING::from(xml.trim_start_matches('\u{feff}')),
        &settings,
    )?;
    Ok(doc)
}

#[test]
fn xml_activation_survives_separate_inventory_and_task_scopes() {
    for xml in ["<Package/>", "<Task/>", "<Package/>"] {
        let _scope = WinRtScope::enter();
        load_xml(xml).unwrap();
    }
}
