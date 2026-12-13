//! Dynamic Resource Allocation inventory and claim correlation.

use super::*;

#[derive(Debug, Clone, Default)]
pub struct DraInventory {
    pub by_node: BTreeMap<String, Vec<DraDevice>>,
    pub cluster: Vec<DraDevice>,
    pub pending_by_node: BTreeMap<String, Vec<model::PendingClaim>>,
    pub pending_cluster: Vec<model::PendingClaim>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DeviceKey {
    driver: String,
    pool: String,
    device: String,
}

impl DeviceKey {
    fn new(driver: &str, pool: &str, device: &str) -> Self {
        Self {
            driver: driver.to_string(),
            pool: pool.to_string(),
            device: device.to_string(),
        }
    }

    fn label(&self) -> String {
        format!("{}/{}/{}", self.driver, self.pool, self.device)
    }
}

#[derive(Debug, Clone)]
enum DeviceScope {
    Node(String),
    Cluster(model::Availability),
}

#[derive(Debug, Clone)]
struct IndexedDevice {
    key: DeviceKey,
    capacity: BTreeMap<String, Quantity>,
    attributes: BTreeMap<String, json::Value>,
    shareable: bool,
    taints: Vec<resourcev1::DeviceTaint>,
    scope: DeviceScope,
    unit: bool,
}

type StatusKey = (String, String, String, Option<String>);

/// Build the DRA portion of the inventory from slices, claims, and pods.
pub fn analyze(
    nodes: &[corev1::Node],
    pods: &[corev1::Pod],
    slices: &[resourcev1::ResourceSlice],
    claims: &[resourcev1::ResourceClaim],
    warnings: &mut Vec<model::Warning>,
) -> anyhow::Result<DraInventory> {
    let selected = nodes
        .iter()
        .map(|node| node.name_any())
        .collect::<BTreeSet<_>>();

    let indexed = index_slices(slices, warnings)?;
    let pods_by_uid: BTreeMap<String, model::PodRef> = pods
        .iter()
        .filter_map(pod_ref)
        .map(|pod| (pod.uid.clone(), pod))
        .collect();

    let mut references: BTreeMap<(String, String), Vec<model::PodRef>> = BTreeMap::new();
    for pod in pods {
        let Some(pod_ref) = pod_ref(pod) else {
            continue;
        };
        if let Some(spec) = pod.spec.as_ref() {
            for claim in spec.resource_claims.as_deref().unwrap_or_default() {
                if let Some(name) = claim.resource_claim_name.as_deref() {
                    references
                        .entry((pod_ref.namespace.clone(), name.to_string()))
                        .or_default()
                        .push(pod_ref.clone());
                }
            }
        }
        if let Some(status) = pod.status.as_ref() {
            for claim in status
                .resource_claim_statuses
                .as_deref()
                .unwrap_or_default()
            {
                if let Some(name) = claim.resource_claim_name.as_deref() {
                    references
                        .entry((pod_ref.namespace.clone(), name.to_string()))
                        .or_default()
                        .push(pod_ref.clone());
                }
            }
        }
    }

    let mut allocations: BTreeMap<DeviceKey, Vec<model::DraAllocation>> = BTreeMap::new();
    let mut claim_faults: BTreeMap<DeviceKey, Vec<Fault>> = BTreeMap::new();
    let mut pending_by_node: BTreeMap<String, Vec<model::PendingClaim>> = BTreeMap::new();
    let mut pending_cluster = Vec::new();

    for claim in claims {
        let Some(namespace) = claim.namespace() else {
            warnings.push(faults::warning(
                "dra-claim-missing-namespace",
                "ignoring a ResourceClaim without a namespace",
            ));
            continue;
        };
        let name = claim.name_any();
        let uid = claim.uid().unwrap_or_default();
        let claim_ref = model::ObjectRef {
            namespace: namespace.clone(),
            name: name.clone(),
            uid: uid.clone(),
        };

        let mut consumers = references
            .get(&(namespace.clone(), name.clone()))
            .cloned()
            .unwrap_or_default();
        if let Some(status) = claim.status.as_ref() {
            for consumer in status.reserved_for.as_deref().unwrap_or_default() {
                if consumer.resource != "pods" {
                    continue;
                }
                if consumer
                    .api_group
                    .as_deref()
                    .is_some_and(|group| !group.is_empty())
                {
                    continue;
                }
                if let Some(pod) = pods_by_uid.get(&consumer.uid) {
                    consumers.push(pod.clone());
                }
            }
        }
        consumers = unique_pods(consumers);

        let Some(status) = claim.status.as_ref() else {
            push_pending(
                &mut pending_by_node,
                &mut pending_cluster,
                &selected,
                claim_ref,
                consumers,
            );
            continue;
        };
        let Some(allocation) = status.allocation.as_ref() else {
            push_pending(
                &mut pending_by_node,
                &mut pending_cluster,
                &selected,
                claim_ref,
                consumers,
            );
            continue;
        };

        let results = allocation
            .devices
            .as_ref()
            .and_then(|devices| devices.results.as_deref())
            .unwrap_or_default();
        if results.is_empty() {
            warnings.push(faults::warning(
                "dra-claim-no-devices",
                format!("claim {namespace}/{name} has an allocation but no device results"),
            ));
            continue;
        }
        let statuses = status_conditions(status);

        for result in results {
            let key = DeviceKey::new(&result.driver, &result.pool, &result.device);
            let Some(device) = indexed.get(&key) else {
                warnings.push(faults::warning(
                    "dra-unknown-device",
                    format!(
                        "claim {namespace}/{name} references unknown device {}",
                        key.label()
                    ),
                ));
                continue;
            };

            if let DeviceScope::Node(node) = &device.scope
                && consumers
                    .iter()
                    .filter_map(|pod| pod.node.as_deref())
                    .any(|pod_node| pod_node != node)
            {
                warnings.push(faults::warning(
                    "dra-cross-node-consumer",
                    format!(
                        "claim {namespace}/{name} consumes node-local device {} from another node",
                        key.label()
                    ),
                ));
            }

            let consumed = consumed_capacity(device, result, warnings)?;
            let allocation = model::DraAllocation {
                claim: claim_ref.clone(),
                request: result.request.clone(),
                share_id: result.share_id.clone(),
                consumed,
                pods: consumers.clone(),
            };
            allocations.entry(key.clone()).or_default().push(allocation);

            let status_key: StatusKey = (
                result.driver.clone(),
                result.pool.clone(),
                result.device.clone(),
                result.share_id.clone(),
            );
            if let Some(conditions) = statuses.get(&status_key) {
                let faults_for_device = claim_faults.entry(key.clone()).or_default();
                if let Some(ready) = conditions
                    .iter()
                    .find(|condition| condition.type_ == "Ready" && condition.status == "False")
                {
                    faults_for_device.push(faults::device_condition_fault(
                        &key.label(),
                        &format!("{namespace}/{name}"),
                        ready,
                        model::FaultKind::DeviceCondition,
                    ));
                }
                for failure in result
                    .binding_failure_conditions
                    .as_deref()
                    .unwrap_or_default()
                {
                    if let Some(condition) = conditions
                        .iter()
                        .find(|condition| condition.type_ == *failure && condition.status == "True")
                    {
                        faults_for_device.push(faults::device_condition_fault(
                            &key.label(),
                            &format!("{namespace}/{name}"),
                            condition,
                            model::FaultKind::BindingFailure,
                        ));
                    }
                }
            }
        }
    }

    let mut inventory: DraInventory = default();
    for (key, device) in indexed {
        let device_allocations = allocations.remove(&key).unwrap_or_default();
        let mut device_faults = taint_faults(&device);
        device_faults.extend(claim_faults.remove(&key).unwrap_or_default());
        faults::sort_faults(&mut device_faults);

        let allocated = allocated_capacity(&device, &device_allocations, warnings)?;
        let faulty = !device_faults.is_empty();
        let (free, faulty_capacity) = free_capacity(&device, &allocated, faulty, warnings)?;

        let mut device_allocations = device_allocations;
        device_allocations.sort_by(|left, right| {
            (
                &left.claim.namespace,
                &left.claim.name,
                &left.request,
                &left.share_id,
            )
                .cmp(&(
                    &right.claim.namespace,
                    &right.claim.name,
                    &right.request,
                    &right.share_id,
                ))
        });

        let output = DraDevice {
            driver: key.driver.clone(),
            pool: key.pool.clone(),
            name: key.device.clone(),
            capacity: device.capacity.clone(),
            allocated,
            free,
            faulty_capacity,
            shareable: device.shareable,
            attributes: device.attributes.clone(),
            allocations: device_allocations,
            faults: device_faults,
            availability: match &device.scope {
                DeviceScope::Node(_) => None,
                DeviceScope::Cluster(availability) => Some(availability.clone()),
            },
        };

        match device.scope {
            DeviceScope::Node(node) => {
                if selected.contains(&node) {
                    inventory.by_node.entry(node).or_default().push(output);
                }
            }
            DeviceScope::Cluster(_) => inventory.cluster.push(output),
        }
    }

    for devices in inventory.by_node.values_mut() {
        devices.sort_by(|left, right| {
            (&left.driver, &left.pool, &left.name).cmp(&(&right.driver, &right.pool, &right.name))
        });
    }
    inventory.cluster.sort_by(|left, right| {
        (&left.driver, &left.pool, &left.name).cmp(&(&right.driver, &right.pool, &right.name))
    });
    for claims in pending_by_node.values_mut() {
        claims.sort_by(|left, right| {
            (&left.namespace, &left.name).cmp(&(&right.namespace, &right.name))
        });
    }
    pending_cluster
        .sort_by(|left, right| (&left.namespace, &left.name).cmp(&(&right.namespace, &right.name)));
    inventory.pending_by_node = pending_by_node;
    inventory.pending_cluster = pending_cluster;

    Ok(inventory)
}

#[derive(Debug, Default)]
struct GroupBuilder {
    scope: String,
    group: BTreeMap<String, String>,
    devices: usize,
    allocated: usize,
    free: usize,
    faulty: usize,
    capacity: BTreeMap<String, Quantity>,
}

type GroupMap = BTreeMap<(u8, Vec<(cli::GroupKey, String)>), GroupBuilder>;

impl GroupBuilder {
    fn new(scope: &str, keys: &[cli::GroupKey], device: &DraDevice) -> Self {
        Self {
            scope: scope.to_string(),
            group: keys
                .iter()
                .map(|key| (key.as_str().to_string(), group_value(device, *key)))
                .collect(),
            ..default()
        }
    }
}

fn group_value(device: &DraDevice, key: cli::GroupKey) -> String {
    match key {
        cli::GroupKey::Driver => device.driver.clone(),
        cli::GroupKey::Type => device
            .attributes
            .get("type")
            .and_then(json::Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        cli::GroupKey::Pool => device.pool.clone(),
        cli::GroupKey::Name => device.name.clone(),
    }
}

/// Aggregate DRA devices by the selected grouping keys and scope.
pub fn group_devices(
    by_node: &BTreeMap<String, Vec<DraDevice>>,
    cluster: &[DraDevice],
    keys: &[cli::GroupKey],
) -> anyhow::Result<Vec<model::DraGroup>> {
    let mut groups: GroupMap = BTreeMap::new();

    for device in by_node.values().flatten() {
        add_to_group(&mut groups, "node", 0, device, keys)?;
    }
    for device in cluster {
        add_to_group(&mut groups, "cluster", 1, device, keys)?;
    }

    Ok(groups
        .into_values()
        .map(|group| model::DraGroup {
            scope: group.scope,
            group: group.group,
            devices: group.devices,
            allocated: group.allocated,
            free: group.free,
            faulty: group.faulty,
            capacity: group.capacity,
        })
        .collect())
}

fn add_to_group(
    groups: &mut GroupMap,
    scope: &str,
    scope_rank: u8,
    device: &DraDevice,
    keys: &[cli::GroupKey],
) -> anyhow::Result<()> {
    let group_key = keys
        .iter()
        .map(|key| (*key, group_value(device, *key)))
        .collect::<Vec<_>>();
    let entry = groups
        .entry((scope_rank, group_key))
        .or_insert_with(|| GroupBuilder::new(scope, keys, device));

    entry.devices += 1;
    let zero = quantity::zero();
    if device.allocated.values().any(|value| value > &zero) {
        entry.allocated += 1;
    }
    if device.free.values().any(|value| value > &zero) {
        entry.free += 1;
    }
    if !device.faults.is_empty() {
        entry.faulty += 1;
    }
    for (name, value) in &device.capacity {
        quantity::add_to(
            &mut entry.capacity,
            name,
            value.clone(),
            &format!("DRA group {scope}/{}", device.driver),
        )?;
    }

    Ok(())
}

fn pod_ref(pod: &corev1::Pod) -> Option<model::PodRef> {
    Some(model::PodRef {
        namespace: pod.namespace()?,
        name: pod.name_any(),
        uid: pod.uid().unwrap_or_default(),
        node: pod.spec.as_ref().and_then(|spec| spec.node_name.clone()),
    })
}

fn unique_pods(pods: Vec<model::PodRef>) -> Vec<model::PodRef> {
    let mut by_uid: BTreeMap<String, model::PodRef> = BTreeMap::new();
    for pod in pods {
        by_uid.entry(pod.uid.clone()).or_insert(pod);
    }
    let mut pods: Vec<_> = by_uid.into_values().collect();
    pods.sort_by(|left, right| (&left.namespace, &left.name).cmp(&(&right.namespace, &right.name)));
    pods
}

fn unique_node(pods: &[model::PodRef]) -> Option<String> {
    let mut nodes = pods.iter().filter_map(|pod| pod.node.clone());
    let first = nodes.next()?;
    if nodes.all(|node| node == first) {
        Some(first)
    } else {
        None
    }
}

fn push_pending(
    by_node: &mut BTreeMap<String, Vec<model::PendingClaim>>,
    cluster: &mut Vec<model::PendingClaim>,
    selected: &BTreeSet<String>,
    claim: model::ObjectRef,
    consumers: Vec<model::PodRef>,
) {
    let node = unique_node(&consumers);
    let pending = model::PendingClaim {
        namespace: claim.namespace,
        name: claim.name,
        uid: claim.uid,
        node: node.clone(),
        reserved_for: consumers,
    };
    match node {
        Some(node) if selected.contains(&node) => {
            by_node.entry(node).or_default().push(pending);
        }
        Some(_) => {}
        None => cluster.push(pending),
    }
}

fn status_conditions(
    status: &resourcev1::ResourceClaimStatus,
) -> BTreeMap<StatusKey, Vec<metav1::Condition>> {
    let mut map = BTreeMap::new();
    for device in status.devices.as_deref().unwrap_or_default() {
        map.insert(
            (
                device.driver.clone(),
                device.pool.clone(),
                device.device.clone(),
                device.share_id.clone(),
            ),
            device.conditions.as_deref().unwrap_or_default().to_vec(),
        );
    }
    map
}

fn consumed_capacity(
    device: &IndexedDevice,
    result: &k8s_openapi::api::resource::v1::DeviceRequestAllocationResult,
    warnings: &mut Vec<model::Warning>,
) -> anyhow::Result<BTreeMap<String, Quantity>> {
    if device.unit {
        return Ok(BTreeMap::from([("count".to_string(), Quantity::from(1))]));
    }
    if !device.shareable {
        return Ok(device.capacity.clone());
    }
    if let Some(consumed) = &result.consumed_capacity {
        let mut map = BTreeMap::new();
        for (key, value) in consumed {
            if device.capacity.contains_key(key) {
                let quantity = quantity::from_api(
                    value,
                    format!("claim consumption {}/{}", device.key.label(), key),
                )?;
                map.insert(key.clone(), quantity);
            }
        }
        return Ok(map);
    }

    warnings.push(faults::warning(
        "dra-missing-consumed-capacity",
        format!(
            "shareable device {} has an allocation without consumedCapacity; assuming full capacity",
            device.key.label()
        ),
    ));
    Ok(device.capacity.clone())
}

fn allocated_capacity(
    device: &IndexedDevice,
    allocations: &[model::DraAllocation],
    warnings: &mut Vec<model::Warning>,
) -> anyhow::Result<BTreeMap<String, Quantity>> {
    let mut allocated: BTreeMap<String, Quantity> = device
        .capacity
        .keys()
        .map(|key| (key.clone(), quantity::zero()))
        .collect();

    if device.unit {
        if !allocations.is_empty() {
            allocated.insert("count".to_string(), Quantity::from(1));
        }
        return Ok(allocated);
    }

    for allocation in allocations {
        for (key, value) in &allocation.consumed {
            if !allocated.contains_key(key) {
                warnings.push(faults::warning(
                    "dra-unknown-capacity",
                    format!(
                        "device {} reports consumed capacity {key}, which it does not publish",
                        device.key.label()
                    ),
                ));
                continue;
            }
            quantity::add_to(
                &mut allocated,
                key,
                value.clone(),
                &format!("device {}", device.key.label()),
            )?;
        }
    }

    Ok(allocated)
}

fn free_capacity(
    device: &IndexedDevice,
    allocated: &BTreeMap<String, Quantity>,
    faulty: bool,
    warnings: &mut Vec<model::Warning>,
) -> anyhow::Result<(BTreeMap<String, Quantity>, BTreeMap<String, Quantity>)> {
    let mut free = BTreeMap::new();
    let mut faulty_capacity = BTreeMap::new();
    let mut overcommitted = false;

    for (key, capacity) in &device.capacity {
        let used = allocated.get(key).cloned().unwrap_or_else(quantity::zero);
        let gap =
            quantity::sub_clamped(capacity, &used, &format!("device {}", device.key.label()))?;
        if used > *capacity {
            overcommitted = true;
        }
        if faulty {
            free.insert(key.clone(), quantity::zero());
            faulty_capacity.insert(key.clone(), gap);
        } else {
            free.insert(key.clone(), gap);
            faulty_capacity.insert(key.clone(), quantity::zero());
        }
    }

    if overcommitted {
        warnings.push(faults::warning(
            "dra-overallocated",
            format!(
                "device {} is allocated beyond its capacity",
                device.key.label()
            ),
        ));
    }

    Ok((free, faulty_capacity))
}

fn taint_faults(device: &IndexedDevice) -> Vec<Fault> {
    device
        .taints
        .iter()
        .filter(|taint| matches!(taint.effect.as_str(), "NoSchedule" | "NoExecute"))
        .map(|taint| Fault {
            scope: model::FaultScope::Device,
            kind: model::FaultKind::DeviceTaint,
            reason: Some(format!("taint {}", taint.key)),
            message: Some(format!("{}: effect {}", device.key.label(), taint.effect)),
            severity: model::Severity::Warning,
            detail: Some(json::json!({
                "device": device.key.label(),
                "key": taint.key,
                "value": taint.value,
                "effect": taint.effect,
                "timeAdded": taint.time_added.as_ref().map(|time| time.0.to_string()),
            })),
        })
        .collect()
}

fn index_slices(
    slices: &[resourcev1::ResourceSlice],
    warnings: &mut Vec<model::Warning>,
) -> anyhow::Result<BTreeMap<DeviceKey, IndexedDevice>> {
    let mut groups: BTreeMap<(String, String), Vec<&resourcev1::ResourceSlice>> = BTreeMap::new();
    for slice in slices {
        groups
            .entry((slice.spec.driver.clone(), slice.spec.pool.name.clone()))
            .or_default()
            .push(slice);
    }

    let mut indexed = BTreeMap::new();
    for ((_driver, _pool), group) in groups {
        let generation = group
            .iter()
            .map(|slice| slice.spec.pool.generation)
            .max()
            .unwrap_or_default();
        let mut current: Vec<&resourcev1::ResourceSlice> = group
            .into_iter()
            .filter(|slice| slice.spec.pool.generation == generation)
            .collect();
        let Some(first) = current.first() else {
            continue;
        };
        let driver = first.spec.driver.clone();
        let pool = first.spec.pool.name.clone();
        let declared = first.spec.pool.resource_slice_count;
        if current.len() as i64 != declared {
            warnings.push(faults::warning(
                "dra-incomplete-pool",
                format!(
                    "pool {driver}/{pool} generation {generation} has {} of {declared} slices; excluding it",
                    current.len()
                ),
            ));
            continue;
        }
        current.sort_by_key(|slice| slice.name_any());

        for slice in current {
            let Some(devices) = slice.spec.devices.as_deref() else {
                warnings.push(faults::warning(
                    "dra-shared-counters-unsupported",
                    format!(
                        "slice {} has no devices (shared counters are unsupported)",
                        slice.name_any()
                    ),
                ));
                continue;
            };

            let per_device = slice.spec.per_device_node_selection.unwrap_or(false);
            if slice
                .spec
                .node_name
                .as_deref()
                .is_some_and(|node| !node.is_empty())
                && per_device
            {
                warnings.push(faults::warning(
                    "dra-invalid-scope",
                    format!(
                        "slice {} sets both nodeName and perDeviceNodeSelection; using nodeName",
                        slice.name_any()
                    ),
                ));
            }

            for device in devices {
                let key = DeviceKey::new(&slice.spec.driver, &slice.spec.pool.name, &device.name);
                if indexed.contains_key(&key) {
                    warnings.push(faults::warning(
                        "dra-duplicate-device",
                        format!("duplicate device {}; keeping the first slice", key.label()),
                    ));
                    continue;
                }

                let scope = resolve_scope(slice, device, warnings);
                let (capacity, unit) = capacity_map(device, &key)?;
                indexed.insert(
                    key.clone(),
                    IndexedDevice {
                        key,
                        capacity,
                        attributes: attributes(device),
                        shareable: device.allow_multiple_allocations.unwrap_or(false),
                        taints: device.taints.clone().unwrap_or_default(),
                        scope,
                        unit,
                    },
                );
            }
        }
    }

    Ok(indexed)
}

fn resolve_scope(
    slice: &resourcev1::ResourceSlice,
    device: &resourcev1::Device,
    warnings: &mut Vec<model::Warning>,
) -> DeviceScope {
    if let Some(node) = slice
        .spec
        .node_name
        .as_deref()
        .filter(|node| !node.is_empty())
    {
        return DeviceScope::Node(node.to_string());
    }
    if slice.spec.per_device_node_selection.unwrap_or(false) {
        if let Some(node) = device.node_name.as_deref().filter(|node| !node.is_empty()) {
            return DeviceScope::Node(node.to_string());
        }
        if device.all_nodes == Some(true) {
            return DeviceScope::Cluster(model::Availability {
                kind: model::AvailabilityKind::AllNodes,
                selector: None,
            });
        }
        if let Some(selector) = &device.node_selector {
            return DeviceScope::Cluster(model::Availability {
                kind: model::AvailabilityKind::NodeSelector,
                selector: json::to_value(selector).ok(),
            });
        }
    }
    if slice.spec.all_nodes == Some(true) {
        return DeviceScope::Cluster(model::Availability {
            kind: model::AvailabilityKind::AllNodes,
            selector: None,
        });
    }
    if let Some(selector) = &slice.spec.node_selector {
        return DeviceScope::Cluster(model::Availability {
            kind: model::AvailabilityKind::NodeSelector,
            selector: json::to_value(selector).ok(),
        });
    }

    warnings.push(faults::warning(
        "dra-unattributed-device",
        format!(
            "device {}/{} is not attributed to a node",
            slice.spec.driver, device.name
        ),
    ));
    DeviceScope::Cluster(model::Availability {
        kind: model::AvailabilityKind::Unattributed,
        selector: None,
    })
}

fn capacity_map(
    device: &resourcev1::Device,
    key: &DeviceKey,
) -> anyhow::Result<(BTreeMap<String, Quantity>, bool)> {
    let mut map = BTreeMap::new();
    for (name, capacity) in device.capacity.as_ref().into_iter().flatten() {
        map.insert(
            name.clone(),
            quantity::from_api(
                &capacity.value,
                format!("device {} capacity {name}", key.label()),
            )?,
        );
    }
    if map.is_empty() {
        map.insert("count".to_string(), Quantity::from(1));
        return Ok((map, true));
    }
    Ok((map, false))
}

fn attributes(device: &resourcev1::Device) -> BTreeMap<String, json::Value> {
    device
        .attributes
        .as_ref()
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| Some((name.clone(), attribute_value(value)?)))
        .collect()
}

fn attribute_value(attribute: &resourcev1::DeviceAttribute) -> Option<json::Value> {
    if let Some(value) = attribute.bool {
        return Some(json::json!(value));
    }
    if let Some(value) = &attribute.bools {
        return Some(json::json!(value));
    }
    if let Some(value) = attribute.int {
        return Some(json::json!(value));
    }
    if let Some(value) = &attribute.ints {
        return Some(json::json!(value));
    }
    if let Some(value) = &attribute.string {
        return Some(json::json!(value));
    }
    if let Some(value) = &attribute.strings {
        return Some(json::json!(value));
    }
    if let Some(value) = &attribute.version {
        return Some(json::json!(value));
    }
    if let Some(value) = &attribute.versions {
        return Some(json::json!(value));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str) -> corev1::Node {
        json::from_value(json::json!({
            "apiVersion": "v1",
            "kind": "Node",
            "metadata": {"name": name},
            "status": {"capacity": {"pods": "110"}, "allocatable": {"pods": "110"}}
        }))
        .expect("node")
    }

    fn pod(
        name: &str,
        node_name: &str,
        claim: Option<&str>,
        template: Option<&str>,
    ) -> corev1::Pod {
        let mut spec = json::json!({
            "containers": [{"name": "c", "image": "example"}],
            "nodeName": node_name
        });
        if let Some(claim) = claim {
            spec["resourceClaims"] = json::json!([{"name": "gpu", "resourceClaimName": claim}]);
        }
        let mut value = json::json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {"name": name, "namespace": "default", "uid": name},
            "spec": spec,
            "status": {"phase": "Running"}
        });
        if let Some(template) = template {
            value["status"]["resourceClaimStatuses"] =
                json::json!([{"name": "gpu", "resourceClaimName": template}]);
        }
        json::from_value(value).expect("pod")
    }

    fn slice(
        name: &str,
        generation: i64,
        count: i64,
        node_name: Option<&str>,
        all_nodes: bool,
        devices: json::Value,
    ) -> resourcev1::ResourceSlice {
        let mut spec = json::json!({
            "driver": "gpu.example.com",
            "pool": {"name": "pool", "generation": generation, "resourceSliceCount": count},
            "devices": devices
        });
        if let Some(node_name) = node_name {
            spec["nodeName"] = json::json!(node_name);
        }
        if all_nodes {
            spec["allNodes"] = json::json!(true);
        }
        json::from_value(json::json!({
            "apiVersion": "resource.k8s.io/v1",
            "kind": "ResourceSlice",
            "metadata": {"name": name},
            "spec": spec
        }))
        .expect("slice")
    }

    fn device(name: &str, memory: &str) -> json::Value {
        json::json!({"name": name, "capacity": {"memory": {"value": memory}}})
    }

    fn claim(
        name: &str,
        allocation: bool,
        pod_name: &str,
        shareable: bool,
    ) -> resourcev1::ResourceClaim {
        let mut value = json::json!({
            "apiVersion": "resource.k8s.io/v1",
            "kind": "ResourceClaim",
            "metadata": {"name": name, "namespace": "default", "uid": name},
            "spec": {"devices": {"requests": [{"name": "gpu", "exactly": {"deviceClassName": "gpu", "count": 1}}]}}
        });
        if allocation {
            value["status"] = json::json!({
                "allocation": {"devices": {"results": [{
                    "driver": "gpu.example.com",
                    "pool": "pool",
                    "device": "gpu-0",
                    "request": "gpu"
                }]}},
                "reservedFor": [{"apiGroup": "", "resource": "pods", "name": pod_name, "uid": pod_name}]
            });
            if shareable {
                value["status"]["allocation"]["devices"]["results"][0]["consumedCapacity"] =
                    json::json!({"memory": "40Gi"});
            }
        }
        json::from_value(value).expect("claim")
    }

    #[test]
    fn node_local_devices_are_indexed_and_allocated() {
        let nodes = vec![node("node-a")];
        let pods = vec![pod("p1", "node-a", Some("claim-a"), None)];
        let slices = vec![slice(
            "s1",
            1,
            1,
            Some("node-a"),
            false,
            json::json!([device("gpu-0", "80Gi")]),
        )];
        let claims = vec![claim("claim-a", true, "p1", false)];
        let mut warnings = Vec::new();
        let inventory = analyze(&nodes, &pods, &slices, &claims, &mut warnings).unwrap();

        let devices = &inventory.by_node["node-a"];
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].capacity["memory"].to_string(), "80Gi");
        assert_eq!(devices[0].allocated["memory"].to_string(), "80Gi");
        assert_eq!(devices[0].free["memory"].to_string(), "0");
        assert_eq!(devices[0].allocations[0].pods[0].name, "p1");
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn highest_generation_and_incomplete_pools_are_handled() {
        let nodes = vec![node("node-a")];
        let old = slice(
            "old",
            1,
            1,
            Some("node-a"),
            false,
            json::json!([device("old", "1Gi")]),
        );
        let new = slice(
            "new",
            2,
            1,
            Some("node-a"),
            false,
            json::json!([device("new", "2Gi")]),
        );
        let mut warnings = Vec::new();
        let inventory = analyze(&nodes, &[], &[old, new], &[], &mut warnings).unwrap();
        assert_eq!(inventory.by_node["node-a"].len(), 1);
        assert_eq!(inventory.by_node["node-a"][0].name, "new");

        let incomplete = slice(
            "partial",
            3,
            2,
            Some("node-a"),
            false,
            json::json!([device("partial", "1Gi")]),
        );
        let mut warnings = Vec::new();
        let inventory = analyze(&nodes, &[], &[incomplete], &[], &mut warnings).unwrap();
        assert!(inventory.by_node.is_empty());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "dra-incomplete-pool")
        );
    }

    #[test]
    fn cluster_wide_and_per_device_scopes_are_separated() {
        let nodes = vec![node("node-a"), node("node-b")];
        let all = slice(
            "all",
            1,
            1,
            None,
            true,
            json::json!([device("shared", "10Gi")]),
        );
        let per_device: resourcev1::ResourceSlice = json::from_value(json::json!({
            "apiVersion": "resource.k8s.io/v1",
            "kind": "ResourceSlice",
            "metadata": {"name": "per-device"},
            "spec": {
                "driver": "gpu.example.com",
                "pool": {"name": "per-device-pool", "generation": 1, "resourceSliceCount": 1},
                "perDeviceNodeSelection": true,
                "devices": [{"name": "dev-a", "nodeName": "node-b", "capacity": {"memory": {"value": "20Gi"}}}]
            }
        }))
        .unwrap();

        let inventory = analyze(&nodes, &[], &[all, per_device], &[], &mut Vec::new()).unwrap();
        assert_eq!(inventory.cluster.len(), 1);
        assert_eq!(inventory.by_node["node-b"][0].name, "dev-a");
        assert!(!inventory.by_node.contains_key("node-a"));
    }

    #[test]
    fn template_claims_are_correlated_to_pods() {
        let nodes = vec![node("node-a")];
        let pods = vec![pod("p1", "node-a", None, Some("generated-claim"))];
        let slices = vec![slice(
            "s1",
            1,
            1,
            Some("node-a"),
            false,
            json::json!([device("gpu-0", "80Gi")]),
        )];
        let claims = vec![claim("generated-claim", true, "p1", false)];
        let inventory = analyze(&nodes, &pods, &slices, &claims, &mut Vec::new()).unwrap();
        assert_eq!(
            inventory.by_node["node-a"][0].allocations[0].pods[0].name,
            "p1"
        );
    }

    #[test]
    fn pending_claims_are_not_counted_as_allocated() {
        let nodes = vec![node("node-a")];
        let pods = vec![pod("p1", "node-a", Some("claim-a"), None)];
        let slices = vec![slice(
            "s1",
            1,
            1,
            Some("node-a"),
            false,
            json::json!([device("gpu-0", "80Gi")]),
        )];
        let claims = vec![claim("claim-a", false, "p1", false)];
        let inventory = analyze(&nodes, &pods, &slices, &claims, &mut Vec::new()).unwrap();
        assert_eq!(
            inventory.by_node["node-a"][0].allocated["memory"].to_string(),
            "0"
        );
        assert_eq!(inventory.pending_by_node["node-a"].len(), 1);
    }

    #[test]
    fn shareable_capacity_uses_consumed_amounts() {
        let nodes = vec![node("node-a")];
        let pods = vec![pod("p1", "node-a", Some("claim-a"), None)];
        let mut slice = slice(
            "s1",
            1,
            1,
            Some("node-a"),
            false,
            json::json!([
                {"name": "gpu-0", "allowMultipleAllocations": true, "capacity": {"memory": {"value": "80Gi"}}}
            ]),
        );
        slice.spec.devices.as_mut().unwrap()[0].allow_multiple_allocations = Some(true);
        let claims = vec![claim("claim-a", true, "p1", true)];
        let inventory = analyze(&nodes, &pods, &[slice], &claims, &mut Vec::new()).unwrap();
        assert_eq!(
            inventory.by_node["node-a"][0].allocated["memory"].to_string(),
            "40Gi"
        );
        assert_eq!(
            inventory.by_node["node-a"][0].free["memory"].to_string(),
            "40Gi"
        );
    }

    #[test]
    fn taints_and_none_taints_affect_fault_and_free_capacity() {
        let nodes = vec![node("node-a")];
        let devices = json::json!([
            {
                "name": "bad",
                "capacity": {"memory": {"value": "80Gi"}},
                "taints": [{"key": "gpu.example.com/health", "value": "unhealthy", "effect": "NoSchedule"}]
            },
            {
                "name": "benign",
                "capacity": {"memory": {"value": "80Gi"}},
                "taints": [{"key": "maintenance", "effect": "None"}]
            }
        ]);
        let inventory = analyze(
            &nodes,
            &[],
            &[slice("s1", 1, 1, Some("node-a"), false, devices)],
            &[],
            &mut Vec::new(),
        )
        .unwrap();
        let by_name: BTreeMap<_, _> = inventory.by_node["node-a"]
            .iter()
            .map(|device| (device.name.as_str(), device))
            .collect();
        assert!(
            by_name["bad"]
                .faults
                .iter()
                .any(|fault| fault.kind == model::FaultKind::DeviceTaint)
        );
        assert_eq!(by_name["bad"].free["memory"].to_string(), "0");
        assert_eq!(by_name["bad"].faulty_capacity["memory"].to_string(), "80Gi");
        assert!(by_name["benign"].faults.is_empty());
        assert_eq!(by_name["benign"].free["memory"].to_string(), "80Gi");
    }

    #[test]
    fn ready_false_and_binding_failures_are_faults() {
        let nodes = vec![node("node-a")];
        let pods = vec![pod("p1", "node-a", Some("claim-a"), None)];
        let slices = vec![slice(
            "s1",
            1,
            1,
            Some("node-a"),
            false,
            json::json!([device("gpu-0", "80Gi")]),
        )];
        let mut value = json::json!({
            "apiVersion": "resource.k8s.io/v1",
            "kind": "ResourceClaim",
            "metadata": {"name": "claim-a", "namespace": "default", "uid": "claim-a"},
            "spec": {"devices": {"requests": [{"name": "gpu", "exactly": {"deviceClassName": "gpu", "count": 1}}]}},
            "status": {
                "allocation": {"devices": {"results": [{
                    "driver": "gpu.example.com",
                    "pool": "pool",
                    "device": "gpu-0",
                    "request": "gpu",
                    "bindingFailureConditions": ["BindingFailed"]
                }]}},
                "devices": [{
                    "driver": "gpu.example.com",
                    "pool": "pool",
                    "device": "gpu-0",
                    "conditions": [
                        {"type": "Ready", "status": "False", "reason": "NotReady", "message": "device down", "lastTransitionTime": "2026-12-11T09:00:00Z"},
                        {"type": "BindingFailed", "status": "True", "reason": "BindFailed", "message": "bind failed", "lastTransitionTime": "2026-12-11T09:00:00Z"}
                    ]
                }],
                "reservedFor": [{"apiGroup": "", "resource": "pods", "name": "p1", "uid": "p1"}]
            }
        });
        let claim: resourcev1::ResourceClaim = json::from_value(value.take()).unwrap();
        let inventory = analyze(&nodes, &pods, &slices, &[claim], &mut Vec::new()).unwrap();
        let kinds: BTreeSet<_> = inventory.by_node["node-a"][0]
            .faults
            .iter()
            .map(|fault| fault.kind)
            .collect();
        assert!(kinds.contains(&model::FaultKind::DeviceCondition));
        assert!(kinds.contains(&model::FaultKind::BindingFailure));
    }

    #[test]
    fn reserved_for_only_correlates_when_allocation_exists() {
        let nodes = vec![node("node-a")];
        let pods = vec![pod("p1", "node-a", Some("claim-a"), None)];
        let slices = vec![slice(
            "s1",
            1,
            1,
            Some("node-a"),
            false,
            json::json!([device("gpu-0", "80Gi")]),
        )];
        let claims = vec![claim("claim-a", true, "p1", false)];
        let inventory = analyze(&nodes, &pods, &slices, &claims, &mut Vec::new()).unwrap();
        assert_eq!(
            inventory.by_node["node-a"][0].allocations[0].pods[0].uid,
            "p1"
        );
    }

    #[test]
    fn duplicate_devices_and_counter_slices_warn() {
        let nodes = vec![node("node-a")];
        let first = slice(
            "a",
            1,
            2,
            Some("node-a"),
            false,
            json::json!([device("dup", "1Gi")]),
        );
        let second = slice(
            "b",
            1,
            2,
            Some("node-a"),
            false,
            json::json!([device("dup", "2Gi")]),
        );
        let counters: resourcev1::ResourceSlice = json::from_value(json::json!({
            "apiVersion": "resource.k8s.io/v1",
            "kind": "ResourceSlice",
            "metadata": {"name": "counters"},
            "spec": {
                "driver": "counter.example.com",
                "pool": {"name": "counters", "generation": 1, "resourceSliceCount": 1},
                "sharedCounters": []
            }
        }))
        .unwrap();
        let mut warnings = Vec::new();
        let inventory =
            analyze(&nodes, &[], &[first, second, counters], &[], &mut warnings).unwrap();
        assert_eq!(inventory.by_node["node-a"].len(), 1);
        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "dra-duplicate-device")
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "dra-shared-counters-unsupported")
        );
    }

    #[test]
    fn capacity_less_devices_use_a_count_unit() {
        let nodes = vec![node("node-a")];
        let pods = vec![pod("p1", "node-a", Some("claim-a"), None)];
        let slices = vec![slice(
            "s1",
            1,
            1,
            Some("node-a"),
            false,
            json::json!([{"name": "gpu-0"}]),
        )];
        let claims = vec![claim("claim-a", true, "p1", false)];
        let inventory = analyze(&nodes, &pods, &slices, &claims, &mut Vec::new()).unwrap();
        let device = &inventory.by_node["node-a"][0];
        assert_eq!(device.capacity["count"].to_string(), "1");
        assert_eq!(device.allocated["count"].to_string(), "1");
        assert_eq!(device.free["count"].to_string(), "0");
    }

    #[test]
    fn shareable_overallocation_warns_and_floors_free() {
        let nodes = vec![node("node-a")];
        let pods = vec![pod("p1", "node-a", Some("claim-a"), None)];
        let slices = vec![slice(
            "s1",
            1,
            1,
            Some("node-a"),
            false,
            json::json!([
                {"name": "gpu-0", "allowMultipleAllocations": true, "capacity": {"memory": {"value": "10Gi"}}}
            ]),
        )];
        let claim: resourcev1::ResourceClaim = json::from_value(json::json!({
            "apiVersion": "resource.k8s.io/v1",
            "kind": "ResourceClaim",
            "metadata": {"name": "claim-a", "namespace": "default", "uid": "claim-a"},
            "spec": {"devices": {"requests": [{"name": "gpu", "exactly": {"deviceClassName": "gpu", "count": 1}}]}},
            "status": {
                "allocation": {"devices": {"results": [{
                    "driver": "gpu.example.com",
                    "pool": "pool",
                    "device": "gpu-0",
                    "request": "gpu",
                    "consumedCapacity": {"memory": "12Gi"}
                }]}},
                "reservedFor": [{"apiGroup": "", "resource": "pods", "name": "p1", "uid": "p1"}]
            }
        }))
        .unwrap();
        let mut warnings = Vec::new();
        let inventory = analyze(&nodes, &pods, &slices, &[claim], &mut warnings).unwrap();
        assert_eq!(
            inventory.by_node["node-a"][0].free["memory"].to_string(),
            "0"
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "dra-overallocated")
        );
    }

    #[test]
    fn orphan_allocations_are_counted_without_pods() {
        let nodes = vec![node("node-a")];
        let slices = vec![slice(
            "s1",
            1,
            1,
            Some("node-a"),
            false,
            json::json!([device("gpu-0", "80Gi")]),
        )];
        let claim: resourcev1::ResourceClaim = json::from_value(json::json!({
            "apiVersion": "resource.k8s.io/v1",
            "kind": "ResourceClaim",
            "metadata": {"name": "orphan", "namespace": "default", "uid": "orphan"},
            "spec": {"devices": {"requests": [{"name": "gpu", "exactly": {"deviceClassName": "gpu", "count": 1}}]}},
            "status": {"allocation": {"devices": {"results": [{
                "driver": "gpu.example.com",
                "pool": "pool",
                "device": "gpu-0",
                "request": "gpu"
            }]}}}
        }))
        .unwrap();
        let inventory = analyze(&nodes, &[], &slices, &[claim], &mut Vec::new()).unwrap();
        assert_eq!(
            inventory.by_node["node-a"][0].allocated["memory"].to_string(),
            "80Gi"
        );
        assert!(
            inventory.by_node["node-a"][0].allocations[0]
                .pods
                .is_empty()
        );
    }

    #[test]
    fn cross_node_consumers_warn_but_stay_attributed_to_the_slice_node() {
        let nodes = vec![node("node-a"), node("node-b")];
        let pods = vec![
            pod("p1", "node-a", Some("claim-a"), None),
            pod("p2", "node-b", Some("claim-a"), None),
        ];
        let slices = vec![slice(
            "s1",
            1,
            1,
            Some("node-a"),
            false,
            json::json!([device("gpu-0", "80Gi")]),
        )];
        let claim: resourcev1::ResourceClaim = json::from_value(json::json!({
            "apiVersion": "resource.k8s.io/v1",
            "kind": "ResourceClaim",
            "metadata": {"name": "claim-a", "namespace": "default", "uid": "claim-a"},
            "spec": {"devices": {"requests": [{"name": "gpu", "exactly": {"deviceClassName": "gpu", "count": 1}}]}},
            "status": {
                "allocation": {"devices": {"results": [{
                    "driver": "gpu.example.com",
                    "pool": "pool",
                    "device": "gpu-0",
                    "request": "gpu"
                }]}},
                "reservedFor": [
                    {"apiGroup": "", "resource": "pods", "name": "p1", "uid": "p1"},
                    {"apiGroup": "", "resource": "pods", "name": "p2", "uid": "p2"}
                ]
            }
        }))
        .unwrap();
        let mut warnings = Vec::new();
        let inventory = analyze(&nodes, &pods, &slices, &[claim], &mut warnings).unwrap();
        assert!(
            inventory.by_node["node-a"][0]
                .allocations
                .iter()
                .any(|allocation| allocation.pods.len() == 2)
        );
        assert!(inventory.by_node.get("node-b").is_none_or(Vec::is_empty));
        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "dra-cross-node-consumer")
        );
    }
}
