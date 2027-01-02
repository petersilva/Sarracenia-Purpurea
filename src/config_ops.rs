use anyhow::{bail, Context, Result};
use sr4p::config::credentials::Credential;
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

const COMPONENTS: &[&str] = &[
    "subscribe",
    "poll",
    "post",
    "watch",
    "winnow",
    "shovel",
    "sender",
    "cpost",
    "cpump",
    "report",
    "sarra",
];
const GROUP_FILES: &[&str] = &["admin.conf", "credentials.conf", "default.conf", "default.inc"];

#[derive(Debug)]
enum CopyEntry {
    Directory(PathBuf),
    File { source: PathBuf, relative_destination: PathBuf },
}

#[derive(Debug)]
struct StagedFile {
    temporary: PathBuf,
    destination: PathBuf,
    backup: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct MovePlan {
    pub config_root: PathBuf,
    pub source_file: PathBuf,
    pub destination_file: PathBuf,
    pub source_group: String,
    pub component: String,
}

pub fn normalized_group(group: Option<&str>) -> Result<String> {
    let Some(group) = group.filter(|group| !group.is_empty() && *group != "default") else {
        return Ok(String::new());
    };
    let path = Path::new(group);
    if path.is_absolute() || path.components().any(|component| !matches!(component, Component::Normal(_))) {
        bail!("invalid config group path: {group}");
    }
    let parts: Vec<_> = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        bail!("invalid empty config group path");
    }
    Ok(parts.join("/"))
}

fn require_local_config_root(config_root: &Path) -> Result<()> {
    if config_root.to_string_lossy().starts_with("ssh://") {
        bail!("add and move require a local config directory; SSH config trees are not supported");
    }
    Ok(())
}

fn group_root(config_root: &Path, group: &str) -> PathBuf {
    if group.is_empty() {
        config_root.to_path_buf()
    } else {
        config_root.join(group)
    }
}

fn validate_source_file(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path).with_context(|| format!("reading source {}", path.display()))?;
    if metadata.file_type().is_symlink() {
        bail!("refusing to add symlink source {}", path.display());
    }
    if !metadata.is_file() {
        bail!("expected a regular file: {}", path.display());
    }
    Ok(())
}

fn validate_source_directory(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path).with_context(|| format!("reading source {}", path.display()))?;
    if metadata.file_type().is_symlink() {
        bail!("refusing to add symlink source {}", path.display());
    }
    if !metadata.is_dir() {
        bail!("expected a directory: {}", path.display());
    }
    Ok(())
}

fn is_component(name: &str) -> bool {
    COMPONENTS.contains(&name)
}

fn is_group_file(name: &str) -> bool {
    GROUP_FILES.contains(&name)
}

fn collect_tree(source: &Path, relative: &Path, entries: &mut Vec<CopyEntry>) -> Result<()> {
    validate_source_directory(source)?;
    if !relative.as_os_str().is_empty() {
        entries.push(CopyEntry::Directory(relative.to_path_buf()));
    }

    let mut children: Vec<_> = fs::read_dir(source)
        .with_context(|| format!("reading source directory {}", source.display()))?
        .collect::<std::io::Result<Vec<_>>>()?;
    children.sort_by_key(|entry| entry.file_name());

    for child in children {
        let source_child = child.path();
        let name = child.file_name();
        let relative_child = relative.join(&name);
        let file_type = fs::symlink_metadata(&source_child)?.file_type();
        if file_type.is_symlink() {
            bail!("refusing to copy symlink {}", source_child.display());
        } else if file_type.is_dir() {
            collect_tree(&source_child, &relative_child, entries)?;
        } else if file_type.is_file() {
            entries.push(CopyEntry::File {
                source: source_child,
                relative_destination: relative_child,
            });
        }
    }
    Ok(())
}

fn collect_entry(source: &Path, relative: &Path, entries: &mut Vec<CopyEntry>) -> Result<()> {
    let file_type = fs::symlink_metadata(source)?.file_type();
    if file_type.is_symlink() {
        bail!("refusing to copy symlink {}", source.display());
    }
    if file_type.is_dir() {
        collect_tree(source, relative, entries)
    } else if file_type.is_file() {
        entries.push(CopyEntry::File {
            source: source.to_path_buf(),
            relative_destination: relative.to_path_buf(),
        });
        Ok(())
    } else {
        bail!("unsupported source entry: {}", source.display())
    }
}

fn add_directory_entries(source: &Path, entries: &mut Vec<CopyEntry>) -> Result<()> {
    validate_source_directory(source)?;
    let source_name = source.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let mut children: Vec<_> = fs::read_dir(source)
        .with_context(|| format!("reading source directory {}", source.display()))?
        .collect::<std::io::Result<Vec<_>>>()?;
    children.sort_by_key(|entry| entry.file_name());

    // A component directory supplied directly is installed under that
    // component. A tree containing component directories is already a group
    // tree, so preserve its structure.
    if is_component(source_name) {
        for child in children {
            let child_name = child.file_name();
            collect_entry(&child.path(), &Path::new(source_name).join(child_name), entries)?;
        }
        return Ok(());
    }

    let contains_components = children.iter().any(|entry| {
        entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false)
            && entry.file_name().to_str().map(is_component).unwrap_or(false)
    });
    if contains_components {
        return collect_tree(source, Path::new(""), entries);
    }

    let has_flat_configs = children.iter().any(|entry| {
        entry.file_type().map(|kind| kind.is_file()).unwrap_or(false)
            && entry.path().extension().and_then(|extension| extension.to_str()) == Some("conf")
    });
    for child in children {
        let source_child = child.path();
        let child_name = child.file_name();
        let file_type = fs::symlink_metadata(&source_child)?.file_type();
        if file_type.is_symlink() {
            bail!("refusing to copy symlink {}", source_child.display());
        }
        let relative_destination = if file_type.is_file()
            && has_flat_configs
            && source_child.extension().and_then(|extension| extension.to_str()) == Some("conf")
            && !child_name.to_str().map(is_group_file).unwrap_or(false)
        {
            Path::new("subscribe").join(&child_name)
        } else {
            PathBuf::from(&child_name)
        };
        if file_type.is_dir() {
            collect_tree(&source_child, &relative_destination, entries)?;
        } else if file_type.is_file() {
            entries.push(CopyEntry::File {
                source: source_child,
                relative_destination,
            });
        }
    }
    Ok(())
}

#[derive(Debug, Hash, PartialEq, Eq)]
struct CredentialIdentity {
    protocol: String,
    username: String,
    host: String,
}

fn credential_identity(line: &str) -> Option<CredentialIdentity> {
    let credential = Credential::parse(line.trim()).ok()?;
    Some(CredentialIdentity {
        protocol: credential.url.scheme().to_ascii_lowercase(),
        username: credential.url.username().to_string(),
        host: credential.url.host_str()?.to_ascii_lowercase(),
    })
}

fn credential_keys(contents: &str) -> HashSet<CredentialIdentity> {
    contents
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .filter_map(credential_identity)
        .collect()
}

fn merged_credentials(source: &Path, destination: &Path, global_credentials: &Path) -> Result<Vec<u8>> {
    let source_text = fs::read_to_string(source).with_context(|| format!("reading {}", source.display()))?;
    let existing_destination = if destination.is_file() {
        Some(fs::read_to_string(destination).with_context(|| format!("reading {}", destination.display()))?)
    } else {
        None
    };
    if destination.exists() && existing_destination.is_none() {
        bail!("credentials destination is not a regular file: {}", destination.display());
    }
    let global_text = if global_credentials.is_file() {
        fs::read_to_string(global_credentials).with_context(|| format!("reading {}", global_credentials.display()))?
    } else {
        String::new()
    };

    let mut seen = credential_keys(&global_text);
    if let Some(existing) = &existing_destination {
        seen.extend(credential_keys(existing));
    }

    let mut additions = String::new();
    for line_with_ending in source_text.split_inclusive('\n') {
        let (line, ending) = line_with_ending
            .strip_suffix('\n')
            .map(|line| (line, "\n"))
            .unwrap_or((line_with_ending, ""));
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            additions.push_str(line);
            additions.push_str(ending);
            continue;
        }
        if let Some(identity) = credential_identity(line) {
            if seen.contains(&identity) {
                additions.push('#');
            } else {
                seen.insert(identity);
            }
        }
        additions.push_str(line);
        additions.push_str(ending);
    }

    let mut combined = existing_destination.unwrap_or_default();
    if !combined.is_empty() && !combined.ends_with('\n') && !additions.is_empty() {
        combined.push('\n');
    }
    combined.push_str(&additions);
    Ok(combined.into_bytes())
}

fn temporary_sibling(destination: &Path, suffix: &str, index: usize) -> PathBuf {
    let name = destination.file_name().unwrap_or_default().to_string_lossy();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    for sequence in 0u32.. {
        let candidate = destination.with_file_name(format!(
            ".{name}.sr4p-add-{}-{nonce}-{index}-{sequence}.{suffix}",
            std::process::id()
        ));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    unreachable!("temporary path sequence is unbounded")
}

fn ensure_destination_directory(root: &Path, directory: &Path, created: &mut Vec<PathBuf>) -> Result<()> {
    if directory == root {
        return Ok(());
    }
    if !directory.starts_with(root) {
        bail!("destination escaped config directory: {}", directory.display());
    }
    if let Ok(metadata) = fs::symlink_metadata(directory) {
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            bail!("destination path is not a real directory: {}", directory.display());
        }
        return Ok(());
    }
    let parent = directory
        .parent()
        .ok_or_else(|| anyhow::anyhow!("destination has no parent: {}", directory.display()))?;
    ensure_destination_directory(root, parent, created)?;
    fs::create_dir(directory).with_context(|| format!("creating directory {}", directory.display()))?;
    created.push(directory.to_path_buf());
    Ok(())
}

fn ensure_existing_directory_path(root: &Path, directory: &Path) -> Result<()> {
    let relative = directory
        .strip_prefix(root)
        .with_context(|| format!("directory {} is outside config root {}", directory.display(), root.display()))?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            bail!("invalid directory path: {}", directory.display());
        };
        current.push(part);
        let metadata =
            fs::symlink_metadata(&current).with_context(|| format!("reading source group directory {}", current.display()))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            bail!("source group path is not a real directory: {}", current.display());
        }
    }
    Ok(())
}

fn rollback_add(staged: &[StagedFile], created_directories: &[PathBuf]) {
    for staged_file in staged.iter().rev() {
        let _ = fs::remove_file(&staged_file.destination);
        if let Some(backup) = &staged_file.backup {
            let _ = fs::rename(backup, &staged_file.destination);
        }
        let _ = fs::remove_file(&staged_file.temporary);
    }
    for directory in created_directories.iter().rev() {
        let _ = fs::remove_dir(directory);
    }
}

/// Copy a config file or config tree into a group. Existing config files are
/// never overwritten unless `overwrite` is set; credentials are merged and
/// duplicate global entries are commented out in the added group credentials
/// file.
pub fn add(source: &Path, config_root: &Path, destination_group: Option<&str>, overwrite: bool) -> Result<Vec<PathBuf>> {
    let group = normalized_group(destination_group)?;
    require_local_config_root(config_root)?;
    fs::create_dir_all(config_root).with_context(|| format!("creating config root {}", config_root.display()))?;
    let config_root = fs::canonicalize(config_root)?;
    let destination_root = group_root(&config_root, &group);

    let source_metadata = fs::symlink_metadata(source).with_context(|| format!("reading add source {}", source.display()))?;
    if source_metadata.file_type().is_symlink() {
        bail!("refusing to add symlink source {}", source.display());
    }

    let mut entries = Vec::new();
    if source_metadata.is_dir() {
        add_directory_entries(source, &mut entries)?;
    } else if source_metadata.is_file() {
        validate_source_file(source)?;
        let file_name = source.file_name().unwrap_or_default();
        let name = file_name.to_string_lossy();
        let relative_destination = if name == "credentials.conf" || name == "admin.conf" {
            PathBuf::from(file_name)
        } else if let Some(parent) = source.parent().and_then(Path::file_name).and_then(|part| part.to_str()) {
            if is_component(parent) {
                Path::new(parent).join(file_name)
            } else if name == "default.conf" || name == "default.inc" {
                PathBuf::from(file_name)
            } else {
                Path::new("subscribe").join(file_name)
            }
        } else {
            Path::new("subscribe").join(file_name)
        };
        entries.push(CopyEntry::File {
            source: source.to_path_buf(),
            relative_destination,
        });
    } else {
        bail!("add source is not a regular file or directory: {}", source.display());
    }
    if entries.is_empty() {
        bail!("add source contains no files: {}", source.display());
    }

    let mut seen_destinations = HashSet::new();
    let mut directories = HashSet::new();
    let mut files = Vec::new();
    let global_credentials = config_root.join("credentials.conf");
    for entry in entries {
        match entry {
            CopyEntry::Directory(relative) => {
                if !seen_destinations.insert(relative.clone()) {
                    bail!("duplicate destination in source tree: {}", relative.display());
                }
                directories.insert(relative);
            }
            CopyEntry::File {
                source,
                relative_destination,
            } => {
                if !seen_destinations.insert(relative_destination.clone()) {
                    bail!("duplicate destination in source tree: {}", relative_destination.display());
                }
                let destination = destination_root.join(&relative_destination);
                let is_group_credentials = relative_destination == Path::new("credentials.conf");
                let destination_metadata = match fs::symlink_metadata(&destination) {
                    Ok(metadata) => Some(metadata),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(error) => return Err(error.into()),
                };
                if !overwrite
                    && destination_metadata
                        .as_ref()
                        .map(|metadata| metadata.file_type().is_symlink())
                        .unwrap_or(false)
                {
                    bail!("refusing to overwrite symlink {}", destination.display());
                }
                let contents = if is_group_credentials {
                    Some(merged_credentials(&source, &destination, &global_credentials)?)
                } else {
                    None
                };
                if destination_metadata.is_some() && !is_group_credentials && !overwrite {
                    bail!("{} already exists; refusing to overwrite it", destination.display());
                }
                if source.canonicalize().ok().as_deref() == destination.canonicalize().ok().as_deref() {
                    bail!("source and destination are the same file: {}", source.display());
                }
                files.push((source, destination, contents));
            }
        }
    }

    let mut required_directories = directories
        .into_iter()
        .map(|relative| destination_root.join(relative))
        .collect::<Vec<_>>();
    for (_, destination, _) in &files {
        required_directories.push(
            destination
                .parent()
                .ok_or_else(|| anyhow::anyhow!("destination has no parent: {}", destination.display()))?
                .to_path_buf(),
        );
    }
    required_directories.push(destination_root.clone());
    required_directories.sort();
    required_directories.dedup();

    let mut created_directories = Vec::new();
    for directory in &required_directories {
        if let Err(error) = ensure_destination_directory(&config_root, directory, &mut created_directories) {
            for created in created_directories.iter().rev() {
                let _ = fs::remove_dir(created);
            }
            return Err(error);
        }
    }

    let mut staged: Vec<StagedFile> = Vec::new();
    for (index, (source, destination, contents)) in files.iter().enumerate() {
        let temporary = temporary_sibling(destination, "tmp", index);
        let mut temporary_created = false;
        let stage_result: std::io::Result<()> = if let Some(contents) = contents {
            match OpenOptions::new().create_new(true).write(true).open(&temporary) {
                Ok(file) => {
                    temporary_created = true;
                    let mut file = file;
                    if let Err(error) = file.write_all(contents).and_then(|_| file.flush()) {
                        Err(error)
                    } else {
                        if let Ok(metadata) = fs::metadata(destination).or_else(|_| fs::metadata(source)) {
                            let _ = fs::set_permissions(&temporary, metadata.permissions());
                        }
                        Ok(())
                    }
                }
                Err(error) => Err(error),
            }
        } else {
            match fs::File::open(source) {
                Err(error) => Err(error),
                Ok(mut source_file) => match OpenOptions::new().create_new(true).write(true).open(&temporary) {
                    Err(error) => Err(error),
                    Ok(mut destination_file) => {
                        temporary_created = true;
                        if let Err(error) =
                            io::copy(&mut source_file, &mut destination_file).and_then(|_| destination_file.flush())
                        {
                            Err(error)
                        } else {
                            if let Ok(metadata) = fs::metadata(source) {
                                let _ = fs::set_permissions(&temporary, metadata.permissions());
                            }
                            Ok(())
                        }
                    }
                },
            }
        };
        if let Err(error) = stage_result {
            if temporary_created {
                let _ = fs::remove_file(&temporary);
            }
            for staged_file in &staged {
                let _ = fs::remove_file(&staged_file.temporary);
            }
            for created in created_directories.iter().rev() {
                let _ = fs::remove_dir(created);
            }
            return Err(error).with_context(|| format!("staging {}", source.display()));
        }
        staged.push(StagedFile {
            temporary,
            destination: destination.clone(),
            backup: None,
        });
    }

    for index in 0..staged.len() {
        if staged[index].destination.exists() {
            let backup = temporary_sibling(&staged[index].destination, "bak", index);
            if let Err(error) = fs::rename(&staged[index].destination, &backup) {
                rollback_add(&staged[..index], &created_directories);
                for remaining in &staged[index..] {
                    let _ = fs::remove_file(&remaining.temporary);
                }
                return Err(error).with_context(|| format!("backing up {}", staged[index].destination.display()));
            }
            staged[index].backup = Some(backup);
        }
        if let Err(error) = fs::rename(&staged[index].temporary, &staged[index].destination) {
            if let Some(backup) = &staged[index].backup {
                let _ = fs::rename(backup, &staged[index].destination);
            }
            rollback_add(&staged[..index], &created_directories);
            for remaining in &staged[index..] {
                let _ = fs::remove_file(&remaining.temporary);
            }
            return Err(error).with_context(|| format!("installing {}", staged[index].destination.display()));
        }
    }

    for staged_file in &staged {
        if let Some(backup) = &staged_file.backup {
            if let Err(error) = fs::remove_file(backup) {
                log::warn!("Could not remove temporary credential backup {}: {}", backup.display(), error);
            }
        }
    }
    Ok(staged.into_iter().map(|file| file.destination).collect())
}

fn source_group_from_relative(relative: &Path) -> Result<(String, String, PathBuf)> {
    let parts: Vec<String> = relative
        .components()
        .map(|component| match component {
            Component::Normal(part) => Ok(part.to_string_lossy().into_owned()),
            _ => bail!("invalid config path: {}", relative.display()),
        })
        .collect::<Result<_>>()?;
    if parts.is_empty() {
        bail!("empty config path");
    }
    let file_index = parts.len() - 1;
    if file_index > 0 && is_component(&parts[file_index - 1]) {
        let component_index = file_index - 1;
        return Ok((
            parts[..component_index].join("/"),
            parts[component_index].clone(),
            PathBuf::from(&parts[file_index]),
        ));
    }
    if file_index == 0 {
        return Ok((String::new(), "subscribe".to_string(), PathBuf::from(&parts[0])));
    }
    bail!(
        "config path {} must include a component directory, or specify --source-group and a component path",
        relative.display()
    )
}

fn find_config_file(root: &Path, relative: &Path) -> Result<PathBuf> {
    let mut candidates = vec![relative.to_path_buf()];
    if relative.extension().is_none() {
        candidates.push(relative.with_extension("conf"));
    }
    for candidate in candidates {
        let path = root.join(&candidate);
        if path.is_file() {
            if fs::symlink_metadata(&path)?.file_type().is_symlink() {
                bail!("refusing to move symlink configuration {}", path.display());
            }
            if path.extension().and_then(|extension| extension.to_str()) != Some("conf") {
                bail!("move only accepts .conf configurations: {}", path.display());
            }
            return Ok(path);
        }
    }
    bail!("configuration {} was not found under {}", relative.display(), root.display())
}

pub fn resolve_move(
    config_root: &Path,
    config_path: &str,
    source_group: Option<&str>,
    destination_group: &str,
) -> Result<MovePlan> {
    require_local_config_root(config_root)?;
    let config_root =
        fs::canonicalize(config_root).with_context(|| format!("resolving config directory {}", config_root.display()))?;
    let destination_group = normalized_group(Some(destination_group))?;

    let requested = Path::new(config_path);
    let (source_root, relative, inferred_group) = if let Some(source_group) = source_group {
        let source_group = normalized_group(Some(source_group))?;
        let source_root = group_root(&config_root, &source_group);
        let relative = if requested.is_absolute() {
            requested
                .strip_prefix(&source_root)
                .with_context(|| format!("{} is outside source group {}", requested.display(), source_group))?
                .to_path_buf()
        } else {
            requested.to_path_buf()
        };
        (source_root, relative, source_group)
    } else {
        let relative = if requested.is_absolute() {
            requested
                .strip_prefix(&config_root)
                .with_context(|| format!("{} is outside {}", requested.display(), config_root.display()))?
                .to_path_buf()
        } else {
            requested.to_path_buf()
        };
        let (raw_group, _, _) = source_group_from_relative(&relative)?;
        let group = normalized_group(Some(&raw_group))?;
        let relative_in_group = if raw_group.is_empty() {
            relative
        } else {
            relative
                .strip_prefix(Path::new(&raw_group))
                .with_context(|| format!("could not separate source group {raw_group} from {config_path}"))?
                .to_path_buf()
        };
        (group_root(&config_root, &group), relative_in_group, group)
    };

    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        bail!("configuration path must be relative to its source group: {}", config_path);
    }
    ensure_existing_directory_path(&config_root, &source_root)?;
    let inferred_component = if source_group.is_some() {
        let (group_from_path, component, _) = source_group_from_relative(&relative)?;
        if !group_from_path.is_empty() {
            bail!("{} must be relative to the selected source group", config_path);
        }
        component
    } else {
        let (_, component, _) = source_group_from_relative(&relative)?;
        component
    };

    let source_file = find_config_file(&source_root, &relative)?;
    let source_file = fs::canonicalize(&source_file)?;
    if !source_file.starts_with(&config_root) {
        bail!("source config resolves outside config directory: {}", source_file.display());
    }
    let destination_root = group_root(&config_root, &destination_group);
    let file_name = source_file
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("source config has no file name"))?;
    let destination_file = destination_root.join(inferred_component.as_str()).join(file_name);
    if source_file == destination_file {
        bail!("source and destination are the same configuration");
    }

    Ok(MovePlan {
        config_root,
        source_file,
        destination_file,
        source_group: inferred_group,
        component: inferred_component,
    })
}

pub fn move_file(plan: &MovePlan, overwrite: bool) -> Result<()> {
    if !overwrite {
        match fs::symlink_metadata(&plan.destination_file) {
            Ok(_) => bail!("destination already exists: {}", plan.destination_file.display()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let parent = plan
        .destination_file
        .parent()
        .ok_or_else(|| anyhow::anyhow!("destination has no parent"))?;
    let mut created_directories = Vec::new();
    ensure_destination_directory(&plan.config_root, parent, &mut created_directories)?;
    if let Err(error) = fs::rename(&plan.source_file, &plan.destination_file) {
        for directory in created_directories.iter().rev() {
            let _ = fs::remove_dir(directory);
        }
        return Err(error)
            .with_context(|| format!("moving {} to {}", plan.source_file.display(), plan.destination_file.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn add_maps_flat_configs_into_subscribe_and_creates_destination_group() {
        let temp = tempdir().unwrap();
        let config_root = temp.path().join("config");
        let source = temp.path().join("example");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("one.conf"), "broker amqp://example/").unwrap();
        fs::write(source.join("default.inc"), "sleep 30").unwrap();

        let copied = add(&source, &config_root, Some("examples/demo"), false).unwrap();

        assert!(config_root.join("examples/demo/subscribe/one.conf").exists());
        assert!(config_root.join("examples/demo/default.inc").exists());
        assert_eq!(copied.len(), 2);
    }

    #[test]
    fn add_preserves_component_tree_and_comments_global_credential_duplicates() {
        let temp = tempdir().unwrap();
        let config_root = temp.path().join("config");
        fs::create_dir_all(&config_root).unwrap();
        fs::write(
            config_root.join("credentials.conf"),
            "amqp://alice:global-secret@broker.example/\n",
        )
        .unwrap();
        let source = temp.path().join("example");
        fs::create_dir_all(source.join("post")).unwrap();
        fs::write(source.join("post/feed.conf"), "post_broker amqp://broker.example/").unwrap();
        fs::write(source.join("default.inc"), "sleep 30").unwrap();
        fs::write(
            source.join("credentials.conf"),
            "amqp://alice:example-secret@broker.example/\namqp://bob:unique-secret@broker.example/\n",
        )
        .unwrap();

        add(&source, &config_root, Some("examples/feed"), false).unwrap();

        let group = config_root.join("examples/feed");
        assert!(group.join("post/feed.conf").exists());
        assert!(group.join("default.inc").exists());
        let credentials = fs::read_to_string(group.join("credentials.conf")).unwrap();
        assert!(credentials.starts_with("#amqp://alice:example-secret@broker.example/"));
        assert!(credentials.contains("amqp://bob:unique-secret@broker.example/"));
        assert!(fs::read_to_string(config_root.join("credentials.conf"))
            .unwrap()
            .contains("global-secret"));
    }

    #[test]
    fn add_single_config_infers_its_component_from_parent() {
        let temp = tempdir().unwrap();
        let config_root = temp.path().join("config");
        let source = temp.path().join("examples/post/feed.conf");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, "post_broker amqp://example/").unwrap();

        add(&source, &config_root, Some("examples"), false).unwrap();

        assert!(config_root.join("examples/post/feed.conf").exists());
    }

    #[test]
    fn add_overwrite_replaces_existing_destination() {
        let temp = tempdir().unwrap();
        let config_root = temp.path().join("config");
        let source = temp.path().join("example");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("one.conf"), "broker amqp://example/").unwrap();

        let destination = config_root.join("examples/demo/subscribe/one.conf");
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(&destination, "old content").unwrap();

        // Without overwrite the add is refused.
        assert!(add(&source, &config_root, Some("examples/demo"), false).is_err());

        // With overwrite the existing destination is replaced.
        add(&source, &config_root, Some("examples/demo"), true).unwrap();
        assert_eq!(fs::read_to_string(&destination).unwrap(), "broker amqp://example/");
    }

    #[test]
    fn move_resolves_group_from_path_and_refuses_to_overwrite() {
        let temp = tempdir().unwrap();
        let config_root = temp.path().join("config");
        let source = config_root.join("static_flow/post/feed.conf");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, "sleep 30").unwrap();

        let plan = resolve_move(&config_root, "static_flow/post/feed", None, "hpc-mirroring").unwrap();
        assert_eq!(plan.source_group, "static_flow");
        assert_eq!(plan.component, "post");
        assert_eq!(plan.destination_file, config_root.join("hpc-mirroring/post/feed.conf"));
        move_file(&plan, false).unwrap();
        assert!(!source.exists());
        assert!(plan.destination_file.exists());

        let collision_destination = config_root.join("other-group/post/feed.conf");
        fs::create_dir_all(collision_destination.parent().unwrap()).unwrap();
        fs::write(&collision_destination, "already here").unwrap();
        let collision = resolve_move(&config_root, "hpc-mirroring/post/feed", None, "other-group").unwrap();
        assert!(move_file(&collision, false).is_err());
    }

    #[test]
    fn move_file_overwrite_replaces_existing_destination() {
        let temp = tempdir().unwrap();
        let config_root = temp.path().join("config");
        let source = config_root.join("static_flow/post/feed.conf");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, "sleep 30").unwrap();

        let destination = config_root.join("hpc-mirroring/post/feed.conf");
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(&destination, "already here").unwrap();

        let plan = resolve_move(&config_root, "static_flow/post/feed", None, "hpc-mirroring").unwrap();

        // Without overwrite the move is refused.
        assert!(move_file(&plan, false).is_err());

        // With overwrite the destination is replaced.
        move_file(&plan, true).unwrap();
        assert!(!source.exists());
        assert_eq!(fs::read_to_string(&destination).unwrap(), "sleep 30");
    }

    #[test]
    fn move_accepts_explicit_source_group() {
        let temp = tempdir().unwrap();
        let config_root = temp.path().join("config");
        let source = config_root.join("static_flow/post/feed.conf");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, "sleep 30").unwrap();

        let plan = resolve_move(&config_root, "post/feed", Some("static_flow"), "hpc-mirroring").unwrap();
        assert_eq!(plan.source_group, "static_flow");
        assert_eq!(plan.source_file, source.canonicalize().unwrap());
        assert_eq!(plan.destination_file, config_root.join("hpc-mirroring/post/feed.conf"));
    }
}
