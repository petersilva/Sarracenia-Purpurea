# Usage

sr4p is meant to be a drop in replacement for the sr3, the sarracenia implementation, written in Python.
main documentation for the original is at https://metpx.github.io/sarracenia/

Behaviours and options defined over there should, in general, work the same in sr4p.
We have ported all available regression tests over to the rust version, so everything that has a test
in the original works correctly in the rust implementation.

But there are likely gaps, and it hasn't been used enough in practice, so expect some features to be missing.
Please Report any such gaps you find. Such gaps are not hard to fix, just hard to find. Once identified a test is developed, and
the gap will be permanently addressed. As an example, I noticed that passing messages with the *arbitrary* identity algorithm
was not correctly passed between v02 and v03 postformat messages. There is nothing in all the flow and unit tests that
covered that functionality, however once the gap was identified, it was easily addressed.


Differences from sr3 (the Python implementation):

 * when ln -sf occurs, in the rust library, a single message is created coalescing the two separate events
   generated at the file system level. the C-library transmits the two events created independently and thus
   has some potential vulnerability to re-ordering.

 * All components defaults in \<component\>/default.inc so they are user visible, and can be changed by the user.
   This means we can be a bit more opinionated about defaults, since users can change them if they disagree.
   in Python they are built-in.

   * Default *reject .*\.tmp$ is included as component default for post, poll and watch components.
     So flows automatically use that file transfer completion scheme.

 * poll:
   * Default *sleep* setting (which sets the polling scheduled\_interval) is 5 seconds. In sr3, it is 0.1 seconds.
   * Default includes *reject .*\.tmp$* (which you can see in poll/default.inc.) In Python, you have to add that yourself.

 * watch:
   * will create hardlinks events when appropriate, where the python version will just generate a regular file event.

 * cpost, and cpump do not call the c version, but are aliases for the built-in rust post.
   They are present so tests and legacy configurations work unchanged, but use of the components is deprecated.

 * `logRotateInterval` is a duration (default `1d`); it controls when a daemon's active log
   is closed, archived, and reopened. `logRotateCount` (default `5`) limits retained archives;
   `0` keeps all archives. Setting the interval to `0` disables timed rotation. When `logMetrics`
   is enabled, timestamped metrics archives use the same interval and retention count.

  * mqtt: new settings replace the (mosquitto broker specific, and therfore non-standard) max\_inflight\_messages setting
    used in the python implementation.

     * messageCountInFlightReceiveMax: used to specify the amount of messages to allow to be inflight without
       stalling transits. If this number is too low, messages may be lost. Too high, waste of resources.
       sr4p will produce warnings when it is getting too full.
       This MQTTv5 standard setting establishes the *receive_maximum* setting for consuming flows.
      * mqttMessageMaxBytes: maximum inbound MQTT packet size in bytes (default 1MiB). Increase it
        when large block manifests exceed the limit.

  * `tlsRigour` (also accepted as `tls_rigour`) controls certificate verification
    for AMQPS, MQTTS, HTTPS downloads, and the RabbitMQ HTTPS administration API.
    It defaults to `normal`; `strict` requires at least TLS 1.2; `lax` disables
    certificate and hostname verification and should only be used for exceptional
    cases such as a known-invalid certificate.


# Grouped configurations

The traditional layout, with component directories directly under `~/.config/sr4p/`,
is the implicit `default` group and remains compatible with Python `sr3`.

Rust `sr4p` also supports named and nested groups. Put the group directories before
the component directory:

```text
~/.config/sr4p/
├── subscribe/
│   └── public_feed.conf
└── hpc_mirroring/
    ├── sarra/
    │   └── download.conf
    └── small/
        └── shovel/
            └── transfer.conf
```

The nested config belongs to group `hpc_mirroring/small`. Group paths can be used
to select every config in that group and its subgroups:

```sh
sr4p start hpc_mirroring
sr4p status hpc_mirroring/small
sr4p stop hpc_mirroring/small
```

Named groups inherit defaults in layers. For a config at
`~/.config/sr4p/hpc_mirroring/post/tt.conf`, sr4p reads the global defaults,
`post/default.inc`, `hpc_mirroring/default.inc`,
`hpc_mirroring/post/default.inc`, and then `tt.conf`, in that order. Nested
groups add the same pair of `default.inc` layers at each level, outermost
first. The legacy root-level `default.conf` is still read for compatibility;
`default.inc` takes precedence over it.

Group credentials are read from `credentials.conf` at each group level. Lookup
checks the innermost group first, then parent groups outward, and finally the
global `~/.config/sr4p/credentials.conf`.

The status table keeps its existing columns and separates groups with headings.
Per-flow cache/state files are also stored under the group path. Python `sr3`
continues to use the default group; named groups are an `sr4p` extension.
Generated default queue names in named groups include the dotted group path
between the broker user and component (for example,
`q_tfeed.hpc_mirroring.small.winnow.mirror...`). The default group's queue
names are unchanged. Explicit `queueName` templates can use `${CONFIG_GROUP}`
to include the dotted group path themselves.

## Add and move configurations

`sr4p add` copies a config file or config tree into the selected group, creating
the group directories as needed. If the source directory contains component
directories, its tree layout is preserved. A flat directory of `.conf` files is
installed under `subscribe/`. Duplicate credentials already present in the
global `credentials.conf` are copied as comments into the group's credentials
file. Without `--destination-group`, the default group is used. Existing
config files are not overwritten; pass `--wololo` to replace them.

```sh
sr4p add --destination-group hpc_mirroring config/yolo
```

`sr4p move` moves config file(s) between groups. Without config arguments it
moves all configurations; `--source-group` scopes that selection to one group.
Each config must be clean or interactive (not running, not
instantiated), with no files left in its state directory; running or
instantiated flows are refused. Group-level `default.inc` and
`credentials.conf` files are not moved, so review inherited settings after
changing a config's group. Moving more than one configuration requires
`--dangerWillRobinson=N`. Destination configs are not overwritten; pass
`--wololo` to replace them.

```sh
sr4p move --to-group hpc_mirroring post/t_dd01
sr4p move --to-group hpc_mirroring
sr4p move --source-group static_flow --to-group hpc_mirroring
```

## Partitioned consumers

A consumer config can use `exchangeSplit N` to run one worker per partition.
For example, `exchange xs_tfeed_winnow_primary_to_secondary` with
`exchangeSplit 5` starts five instances. They bind to the base exchange with
suffixes `00` through `04`, and each gets a distinct queue. Put `exchangeSplit`
before the first `topic`/`subtopic` directive or any include that defines
bindings. It sets the instance count, so do not also declare `instances`.
Publishers remain responsible for declaring the partition exchanges.
`sr4p show` displays all resolved shard queues and bindings under the single
configuration.

## Converting v2 configurations

Without group options, `sr4p convert` keeps its legacy behavior: it reads from
the sibling `sarra` config tree and writes to the default `sr4p` group. To
convert files already in the `sr4p` tree, specify a source group; an omitted
group defaults to `default`:

```sh
sr4p convert --source-group default --destination-group converted winnow/mirror.conf
```

To convert in place, use the same group for source and destination and confirm
the overwrite with `--wololo`:

```sh
sr4p --wololo convert --source-group default --destination-group default winnow/mirror.conf
```

For multiple overwrites, also provide `--dangerWillRobinson` with the number
of files being converted. Named destination groups are an sr4p extension.

# The GUI

The GUI is unique to Sarracenia Purpurea. Invoke it with:

```

  sr3rs_ui

```

Below is a sample snapshot (taken of v0.1.1) of what the GUI looks like: 

* There are nodes representing the currently installed configuration (under ~/.config/sr4p)
* All nodes can be dragged around the canvas for aesthetic/readbility reasons.
* groups can be selected and dragged as a group
* Nodes
   * rhomboids represent exchanges that are published to.
   * cylinders represent storage (where files are written and read.)
   * rectangles are configurations that can be right clicked on to
   * circles represent external brokers.

* Configuration Colours:
   * yellow -- interactive.
   * gray -- stopped or inactive.
   * green -- running
   * lighter green -- wVip
* blue -- stopped
* purple -- exchanges.

* Secondary/Right-Click Configuration actions
   * Edit - brings up the configuration file to allow editing.
   * Show - shows the resolved configuration, as well as the log file.
   * Start/Stop/Enable/Disable - same functions as in sr4p cli.

![GUI snapshot](../../gui_snapshot.png)


