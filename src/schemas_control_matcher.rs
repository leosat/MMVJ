use deserialize_untagged_verbose_error::DeserializeUntaggedVerboseError;
use serde::Serialize;
use traversable::{Traversable, TraversableMut};

#[cfg(feature = "midi")]
use crate::schemas_midi::MidiControlMatcherCfg;
use crate::{
    base_num::BaseIntNumT,
    mapped_controls::MappedCtls,
    num_interval::NumInterval,
    schemas_common::WithRuntimeId,
    schemas_hid::HidControlMatcherCfg,
    schemas_value::{WithLastKnownIO, WithLastKnownIOSettable, WithNumericValue, WithNumericValueSettable},
};
use crate::{relativity::Relativity, schemas_common::WithWritebackShadowing};

#[derive(
    Debug, Clone, Serialize, DeserializeUntaggedVerboseError, PartialEq, TraversableMut, Traversable, PartialOrd,
)]
#[serde(untagged)]
pub(crate) enum ControlMatchers {
    #[cfg(feature = "midi")]
    Midi(MidiControlMatcherCfg),
    Hid(HidControlMatcherCfg),
}

impl WithWritebackShadowing for ControlMatchers {
    type LastActiveInputIdInT = usize;
    type LastActiveInputIdOutT = usize;
    fn writeback_shadowing_set_last_active_input_id(&self, active_input_id: Self::LastActiveInputIdInT) {
        match self {
            #[cfg(feature = "midi")]
            ControlMatchers::Midi(m) => m.writeback_shadowing_set_last_active_input_id(active_input_id),
            ControlMatchers::Hid(h) => h.writeback_shadowing_set_last_active_input_id(active_input_id),
        }
    }

    fn writeback_shadowing_get_last_active_input_id(&self) -> Self::LastActiveInputIdOutT {
        match self {
            #[cfg(feature = "midi")]
            ControlMatchers::Midi(m) => m.writeback_shadowing_get_last_active_input_id(),
            ControlMatchers::Hid(h) => h.writeback_shadowing_get_last_active_input_id(),
        }
    }

    fn writeback_shadowing_reset(&self) {
        match self {
            #[cfg(feature = "midi")]
            ControlMatchers::Midi(m) => m.writeback_shadowing_reset(),
            ControlMatchers::Hid(h) => h.writeback_shadowing_reset(),
        }
    }
}

impl WithNumericValueSettable for ControlMatchers {
    fn set_numeric_value(&self, v: Self::ValueT) {
        match self {
            #[cfg(feature = "midi")]
            ControlMatchers::Midi(m) => m.set_numeric_value(v),
            ControlMatchers::Hid(h) => h.set_numeric_value(v),
        }
    }
}

impl WithNumericValue for ControlMatchers {
    type ValueT = BaseIntNumT;

    fn get_numeric_value(&self) -> Self::ValueT {
        match self {
            #[cfg(feature = "midi")]
            ControlMatchers::Midi(m) => m.get_numeric_value() as Self::ValueT,
            ControlMatchers::Hid(h) => h.get_numeric_value(),
        }
    }
}

impl WithLastKnownIO for ControlMatchers {
    type LastKnownIOValueT = BaseIntNumT;
    fn get_last_known_io(&self) -> Self::LastKnownIOValueT {
        match self {
            #[cfg(feature = "midi")]
            ControlMatchers::Midi(m) => m.get_last_known_io() as Self::LastKnownIOValueT,
            ControlMatchers::Hid(h) => h.get_last_known_io(),
        }
    }
}

impl WithLastKnownIOSettable for ControlMatchers {
    type LastKnownIOSettableValueT = <Self as WithLastKnownIO>::LastKnownIOValueT;
    fn set_last_known_io(&self, v: Self::LastKnownIOSettableValueT) {
        match self {
            #[cfg(feature = "midi")]
            ControlMatchers::Midi(m) => m.set_last_known_io(v),
            ControlMatchers::Hid(h) => h.set_last_known_io(v),
        }
    }
}

impl WithRuntimeId for ControlMatchers {
    fn get_id(&self) -> crate::schemas_common::ObjId {
        match self {
            #[cfg(feature = "midi")]
            ControlMatchers::Midi(cm) => cm.get_id(),
            ControlMatchers::Hid(cm) => cm.get_id(),
        }
    }

    fn assign_new_id(&mut self) {
        match self {
            #[cfg(feature = "midi")]
            ControlMatchers::Midi(cm) => cm.assign_new_id(),
            ControlMatchers::Hid(cm) => cm.assign_new_id(),
        }
    }
}

impl ControlMatchers {
    pub(crate) fn get_relativity(&self) -> Relativity {
        match &self {
            #[cfg(feature = "midi")]
            ControlMatchers::Midi(_) => Relativity::Abs,
            ControlMatchers::Hid(cm) => cm.r#type.get_relativity(),
        }
    }

    pub(crate) fn get_interval(&self) -> NumInterval<BaseIntNumT> {
        match &self {
            #[cfg(feature = "midi")]
            ControlMatchers::Midi(cm) => cm.range.cast::<_>().unwrap(),
            ControlMatchers::Hid(cm) => cm.range,
        }
    }

    pub(crate) fn get_type(&self) -> MappedCtls {
        match self {
            #[cfg(feature = "midi")]
            ControlMatchers::Midi(cm) => cm.midi_message.r#type.into(),
            ControlMatchers::Hid(cm) => cm.r#type,
        }
    }
}
