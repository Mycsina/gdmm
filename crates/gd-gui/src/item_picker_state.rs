use std::sync::{
    Arc,
    mpsc::{self, Receiver, TryRecvError},
};

use gd_app::LoadedModel;
use gd_model::build_spec::Build;
use gd_model::items::Slot;

use super::{ItemLayer, ItemPickerLocator, item_picker_candidates, palette};

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct ItemPickerFilters {
    pub(super) rarity: Option<palette::Rarity>,
    pub(super) item_type: Option<String>,
}

pub(super) struct ItemPickerChoice {
    pub(super) locator: ItemPickerLocator,
    pub(super) path: String,
    pub(super) label: String,
    pub(super) required_level: u32,
    pub(super) search_text: String,
    pub(super) rarity: palette::Rarity,
    pub(super) item_type: String,
}

pub(super) struct ItemPickerCatalog {
    pub(super) choices: Vec<ItemPickerChoice>,
    pub(super) by_path: std::collections::HashMap<String, usize>,
    pub(super) types: Vec<String>,
}

impl ItemPickerCatalog {
    pub(super) fn new(choices: Vec<ItemPickerChoice>) -> Self {
        let by_path = choices
            .iter()
            .enumerate()
            .map(|(index, choice)| (choice.path.clone(), index))
            .collect();
        let types = choices
            .iter()
            .map(|choice| choice.item_type.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        Self {
            choices,
            by_path,
            types,
        }
    }
}

struct FilteredChoices {
    query: String,
    filters: ItemPickerFilters,
    indices: Arc<[usize]>,
}

struct PickerRequest {
    model: Arc<LoadedModel>,
    build: Build,
    slot: Slot,
    layer: ItemLayer,
}

impl PickerRequest {
    fn matches(
        &self,
        model: &Arc<LoadedModel>,
        build: &Build,
        slot: Slot,
        layer: ItemLayer,
    ) -> bool {
        Arc::ptr_eq(&self.model, model)
            && self.build == *build
            && self.slot == slot
            && self.layer == layer
    }
}

#[derive(Default)]
pub(super) struct ItemPickerState {
    lifecycle: PickerLifecycle,
    reset_scroll: bool,
}

#[derive(Default)]
enum PickerLifecycle {
    #[default]
    Idle,
    Loading {
        request: PickerRequest,
        receiver: Receiver<ItemPickerCatalog>,
    },
    Ready {
        request: PickerRequest,
        catalog: Arc<ItemPickerCatalog>,
        filtered: Option<FilteredChoices>,
    },
    Failed {
        request: PickerRequest,
    },
}

pub(super) enum ItemPickerView {
    Loading,
    WaitingForPreviousScan,
    CatalogReady,
    Failed,
}

impl ItemPickerState {
    pub(super) fn reset_scroll(&mut self) {
        self.reset_scroll = true;
    }

    pub(super) fn take_scroll_reset(&mut self) -> bool {
        std::mem::take(&mut self.reset_scroll)
    }

    pub(super) fn ensure(
        &mut self,
        model: &Arc<LoadedModel>,
        build: &Build,
        slot: Slot,
        layer: ItemLayer,
        relic_bonus_indices: &Arc<std::collections::HashMap<String, u32>>,
    ) -> ItemPickerView {
        match &self.lifecycle {
            PickerLifecycle::Loading { request, .. } => {
                return if request.matches(model, build, slot, layer) {
                    ItemPickerView::Loading
                } else {
                    ItemPickerView::WaitingForPreviousScan
                };
            }
            PickerLifecycle::Ready { request, .. }
                if request.matches(model, build, slot, layer) =>
            {
                return ItemPickerView::CatalogReady;
            }
            PickerLifecycle::Failed { request } if request.matches(model, build, slot, layer) => {
                return ItemPickerView::Failed;
            }
            _ => {}
        }

        let request = PickerRequest {
            model: Arc::clone(model),
            build: build.clone(),
            slot,
            layer,
        };
        let worker_model = Arc::clone(model);
        let worker_build = build.clone();
        let relic_bonus_indices = Arc::clone(relic_bonus_indices);
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let choices = item_picker_candidates(
                &worker_model,
                &worker_build,
                slot,
                layer,
                &relic_bonus_indices,
            );
            let _ = sender.send(ItemPickerCatalog::new(choices));
        });
        self.lifecycle = PickerLifecycle::Loading { request, receiver };
        ItemPickerView::Loading
    }

    pub(super) fn poll(&mut self, current: Option<(&Arc<LoadedModel>, &Build, Slot, ItemLayer)>) {
        let received = match &self.lifecycle {
            PickerLifecycle::Loading { receiver, .. } => match receiver.try_recv() {
                Ok(choices) => Some(choices),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => None,
            },
            _ => return,
        };
        let PickerLifecycle::Loading { request, .. } = std::mem::take(&mut self.lifecycle) else {
            unreachable!();
        };
        if current
            .is_some_and(|(model, build, slot, layer)| request.matches(model, build, slot, layer))
        {
            self.lifecycle = match received {
                Some(catalog) => PickerLifecycle::Ready {
                    request,
                    catalog: Arc::new(catalog),
                    filtered: None,
                },
                None => PickerLifecycle::Failed { request },
            };
        }
    }

    pub(super) fn catalog(&self) -> Option<Arc<ItemPickerCatalog>> {
        match &self.lifecycle {
            PickerLifecycle::Ready { catalog, .. } => Some(Arc::clone(catalog)),
            _ => None,
        }
    }

    pub(super) fn filtered(&mut self, query: &str, filters: &ItemPickerFilters) -> Arc<[usize]> {
        let PickerLifecycle::Ready {
            catalog, filtered, ..
        } = &mut self.lifecycle
        else {
            return Arc::from([]);
        };
        let query = query.trim().to_ascii_lowercase();
        if let Some(previous) = filtered
            && previous.query == query
            && previous.filters == *filters
        {
            return Arc::clone(&previous.indices);
        }
        self.reset_scroll = true;
        let indices: Arc<[usize]> = catalog
            .choices
            .iter()
            .enumerate()
            .filter(|(_, choice)| {
                filters.rarity.is_none_or(|rarity| choice.rarity == rarity)
                    && filters
                        .item_type
                        .as_ref()
                        .is_none_or(|item_type| choice.item_type == *item_type)
                    && query
                        .split_whitespace()
                        .all(|word| choice.search_text.contains(word))
            })
            .map(|(index, _)| index)
            .collect();
        *filtered = Some(FilteredChoices {
            query,
            filters: filters.clone(),
            indices: Arc::clone(&indices),
        });
        indices
    }

    pub(super) fn retry(&mut self) {
        if matches!(self.lifecycle, PickerLifecycle::Failed { .. }) {
            self.lifecycle = PickerLifecycle::Idle;
        }
    }

    pub(super) fn is_loading(&self) -> bool {
        matches!(self.lifecycle, PickerLifecycle::Loading { .. })
    }
}
