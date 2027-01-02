# SR4P

## sr4p Sarracenia-Purpurea CLI

Manual section

:   1

Date

:   

Version

:   

Manual group

:   MetPX-Sarracenia-Purpurea

### SYNOPSIS

**sr4p** *options* *action* \[ *component/config* \... \]

### DESCRIPTION

Sr4p is a tool to manage a fleet of daemons, whose output is mostly in
log files. Sr4p allows one to start, stop, and inquire the status of
configured Sarracenia-Purpurea flows. It is the primary command line entry point
to Sarracenia 3 ( <https://metpx.github.io/sarracenia/> ) When sr4p is
started up, it reads the entire configuration tree, and the status of
all flows can be queried with, for example *sr4p status*. When
*component/config* is given it is to have sr4p operate on a subset of all
the configurations present.

-   If you already familiar in general with Sarracenia, and are looking
    for information about specific options or directives, best to look
    at [sr4p Options (7)](sr4p_options.7.html)
-   To more easily get started, have a look at [the Subscriber Guide on
    github](../How2Guides/subscriber.html)
-   For a general guide to the interface: see the [Command Line
    Guide](../Explanation/CommandLineGuide.html)

The command line has three major elements: \* options \* action \*
component/config

A flow is a group of processes running using a common component/config.

### OPTIONS

Most options are stored in configuration files referred to by the
*component/config* indicated by the listing file, but on occasion, one
may wish to use command line to override values in the configuration
file. Options are defined in [Sr4p Options (7)](sr4p_options.7.html) Refer
to that manual page for a full discussion. There is one exception:

    -h (or --help) 

The help option is only available on the command line. It is used to get
a prompt describing the subset of options available to override config
file values.

### ACTIONS

The type of action to take. One of:

> -   add: copy to the list of available configurations.
> -   cleanup: deletes the component\'s resources on the server.
> -   clean-restart: stop, cleanup and then start the configuration.
> -   convert: copy configurations from v2 to sr4p location, updating on
>     the way.
> -   declare: creates the component\'s resources on the server.
> -   disable: mark a configuration as ineligible to run.
> -   edit: modify an existing configuration.
> -   enable: mark a configuration as eligible to run.
> -   features: what parts of sr4p are working?
> -   foreground: run a single instance in the foreground logging to
>     stderr
> -   list: list all the configurations available.
> -   list plugins: list all the plugins available.
> -   list examples: list all the plugins available.
> -   move
> -   remove: remove a configuration.
> -   restart: stop and then start the configuration.
> -   run: run as a master process (like start, but don\'t return.)
> -   sanity: looks for instances which have crashed or gotten stuck and
>     restarts them.
> -   show view an interpreted version of a configuration file.
> -   start: start the configuration running
> -   status: check if the configuration is running.
> -   stop: stop the configuration from running

### COMPONENTS

[The Flow Algorithm](../Explanation/Concepts.html#the-flow-algorithm) is
what is run by all sr4p processes. The flow algorithm\'s behaviour is
customized by options, some of which control optional modules
(flowcallbacks) Each component has a different set of default option
settings to cover a common use case.

-   [flow](../Explanation/CommandLineGuide.html#flow) - flux générique,
    pas de valeurs par défaut, bonne base pour la construction de flux
    personalisés.
-   [poll](../Explanation/CommandLineGuide.html#poll) - poll a
    non-sarracenia web or file server to create notification messages
    for processing.
-   [post\|sr4p\_post\|watch](../Explanation/CommandLineGuide.html#post-or-watch) -
    create notification messages for files for processing.
-   [sarra](../Explanation/CommandLineGuide.html#sarra) - download file
    from a remote server to the local one, and re-post them for others.
-   [sender](../Explanation/CommandLineGuide.html#sender) - send files
    from a local server to a remote one.
-   [shovel](../Explanation/CommandLineGuide.html#shovel) - copy
    notification messages, only, not files.
-   [watch](../Explanation/CommandLineGuide.html#watch) - create
    notification messages for each new file that arrives in a directory,
    or at a set path.
-   [winnow](../Explanation/CommandLineGuide.html#winnow) - copy
    notification messages, suppressing duplicates.

### CONFIGURATIONS

When a *component/configuration* pair is specified on the command line,
It is actually building the effective configuration from:

> 1.  default.conf
> 2.  admin.conf
> 3.  \<component\>/default.inc
> 4.  \<component\>/\<config\>.conf

Settings in a default.inc include file (from the parent \<component\>
directory) are read in after the default.conf and prior to
\<component\>/\<config\>.conf. So this allows to override the values for
the component chosen. Options specified in the configuration file
override values in the components\' default.inc. NOTE: default.inc
feature is currently not supported on C components (cpump,cpost)

Options specified on the command line override configuration files.

While one can manage configuration files using the *add*, *remove*,
*list*, *edit*, *disable*, and *enable* actions, one can also do all of
the same activities manually by manipulating files in the settings
directory. The configuration files for an sr4p configuration called
*myflow* would be here:

> -   linux: \~/.config/sarra/subscribe/myflow.conf (as per: [XDG Open
>     Directory
>     Specication](https://specifications.freedesktop.org/basedir-spec/basedir-spec-0.6.rst)
>     )
> -   Windows: %AppDir%/science.gc.ca/sarra/myflow.conf , this might be:
>     C:UserspeterAppDataLocalscience.gc.casarramyflow.conf
> -   MAC: FIXME.

The top of the tree has *\~/.config/sarra/default.conf* which contains
settings that are read as defaults for any component on start up. In the
same directory, *\~/.config/sarra/credentials.conf* contains credentials
(passwords) to be used by sarracenia (
[CREDENTIALS](sr4p_credentials.7.html) for details. )

One can also set the XDG_CONFIG_HOME environment variable to override
default placement, or individual configuration files can be placed in
any directory and invoked with the complete path. When components are
invoked, the provided file is interpreted as a file path (with a .conf
suffix assumed.) If it is not found as a file path, then the component
will look in the component\'s config directory ( **config_dir** /
**component** ) for a matching .conf file.

If it is still not found, it will look for it in the site config dir
(linux: /usr/share/default/sarra/**component**).

Finally, if the user has set option **remote_config** to True and if he
has configured web sites where configurations can be found (option
**remote_config_url**), The program will try to download the named file
from each site until it finds one. If successful, the file is downloaded
to **config_dir/Downloads** and interpreted by the program from there.
There is a similar process for all *plugins* that can be interpreted and
executed within sarracenia components. Components will first look in the
*plugins* directory in the users config tree, then in the site
directory, then in the sarracenia package itself, and finally it will
look remotely.


#### Grouped Configurations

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

## Add and Move Configurations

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


#### Remote Configurations (sr3/Python only)

One can specify URI\'s as configuration files, rather than local files.
Example:

> -   **\--config http://dd.weather.gc.ca/alerts/doc/cap.conf**

On startup, sr4p checks if the local file cap.conf exists in the local
configuration directory. If it does, then the file will be read to find
a line like so:

> -   **\--remote_config_url
>     http://dd.weather.gc.ca/alerts/doc/cap.conf**

In which case, it will check the remote URL and compare the modification
time of the remote file against the local one. The remote file is not
newer, or cannot be reached, then the component will continue with the
local file.

If either the remote file is newer, or there is no local file, it will
be downloaded, and the remote\_config\_url line will be prepended to it,
so that it will continue to self-update in future.

#### Logs

for the logs, look in \~/.cache/sr4p/logs (on linux. Other platforms,
will vary.) To find them on any platform:

    fractal% sr4p list
    User Configurations: (from: /home/peter/.config/sr4p )
    admin.conf                       credentials.conf                 default.conf                     
    logs are in: /home/peter/.cache/sr4p/log

Last line indicates the directory.

### EXAMPLES

Here is a short complete example configuration file:

    broker amqps://dd.weather.gc.ca/

    subtopic model_gem_global.25km.grib2.#
    accept .*

This above file will connect to the dd.weather.gc.ca broker, connecting
as anonymous with password anonymous (defaults) to obtain notification
messages about files in the
<http://dd.weather.gc.ca/model_gem_global/25km/grib2> directory. All
files which arrive in that directory or below it will be downloaded into
the current directory (or just printed to standard output if -n option
was specified.)

A variety of example configuration files are available here:

> <https://github.com/MetPX/sarracenia/tree/main/sarra/examples>

### SEE ALSO

**User Commands:**

[sr4p_post(1)](sr4p_post.1.html) - post file notification messages (python
implementation.)

[sr4p_cpost(1)](sr4p_cpost.1.html) - post file announcemensts (C
implementation.)

[sr4p_cpump(1)](sr4p_cpump.1.html) - C implementation of the shovel
component. (copy notification messages)

**Formats:**

[sr4p_credentials(7)](sr4p_credentials.7.html) - Convert logfile lines to
.save Format for reload/resend.

[sr4p_options(7)](sr4p_options.7.html) - Convert logfile lines to .save
Format for reload/resend.

[sr4p_post(7)](sr4p_post.7.html) - The format of notification messages.

**Home Page:**

<https://petersilva.github.io/Sarracenia-Purpurea> - Sarracenia: a real-time pub/sub
data sharing management toolkit
