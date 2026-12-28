![Viloka](assets/banner.png)

[日本語](README.ja.md)

**Viloka** (pronounced *vee-LOH-kah*) is a fast, lightweight NetCDF and GRIB viewer for macOS and Linux. It gives you a quick look at gridded weather, climate and ocean data, including GrADS binary grids, before you start a more detailed analysis.

**Explore remote data over SSH without copying the files to your computer first.** In Viloka's client–server model, the server reads the files and performs scientific calculations. The client runs a native GUI on your computer and draws the plots there. You can use the mouse, keyboard shortcuts and Unix-style commands in the same session.

**Viloka can calculate and plot quantities that aren't stored in your files.** For example, to see where it's warmer than usual for the time of year, open a temperature record that covers the reference period and enter `anomaly`. Viloka subtracts the climatological mean at each grid point and maps the temperature anomaly. You can also filter a time series, map a horizontal gradient or calculate moisture advection in the same window.

[Install](#install-viloka-on-macos-or-linux) · [SSH](#open-remote-files-over-ssh) · [Data sources](#open-netcdf-grib-and-grads-files) · [Plots](#plot-maps-cross-sections-and-time-series) · [Calculations](#calculate-climatologies-anomalies-and-other-fields) · [Save data](#save-calculated-data) · [Commands and shortcuts](#commands-and-shortcuts)

**No local files?** [Try public ERA5 data directly from Google Cloud](#try-a-public-era5-example).

In this **example session**, Viloka reads daily ERA5 fields over SSH. The demo shows each calculation, with the waiting time shortened.

![Select ERA5 over SSH, map humidity and wind, and integrate zonal moisture advection over pressure. Keep the result as advx_int, then filter 850 hPa zonal wind, save a Hovmöller diagram and inspect a time series.](assets/demo/en.gif)

## Features

- **Choose any two available axes.** Combine longitude, latitude, time and vertical level to draw a map, a vertical cross section or a Hovmöller diagram. Drag to zoom, or Shift-click a point on the map for its time series.
- **Calculate a field in one step.** For example, select specific humidity and enter `integral lev 1000..500` to see the water vapor mass per unit area in the 1000–500 hPa layer (kg m⁻²). With matching winds, `advection horizontal u v` shows how the wind transports moisture. The variables can come from separate files.
- **Switch between the GUI and commands.** For example, to plot an anomaly, choose **Analysis → Anomaly**, press **Ctrl+A** or type `anomaly`. Enter commands in the plot window or at the terminal's `vl>` prompt.
- **Let Viloka choose the colors or set them yourself.** Viloka picks a colormap for the variable and sets the range and interval from the data. Anomalies use a diverging scale centered on zero. For example, specific humidity anomalies use `BrBG` by default, with brown for drier conditions, blue-green for moister conditions and white around zero. You can change the palette, limits and interval, or let the scale follow the region as you zoom.

### Viloka, GrADS, Panoply or Ncview?

Viloka is particularly useful when you want to check a derived field on a remote server. GrADS offers a scripting language for repeatable analyses. Panoply has a wide range of map projections and access to remote catalogs. Ncview lets you step through NetCDF files in X11.

**◎** a particular strength · **○** supported · **△** limited · **—** no equivalent feature identified in the linked documentation

| Feature | Viloka | [GrADS](https://github.com/j-m-adams/GrADS) | [Panoply](https://www.giss.nasa.gov/tools/panoply/) | [Ncview](https://cirrus.ucsd.edu/ncview/) |
|---|:---:|:---:|:---:|:---:|
| Browse NetCDF time steps | ◎ | ○ | ○ | ◎ |
| Read [GRIB files](#open-netcdf-grib-and-grads-files) | ○ | ○ | ○ | — |
| Point-and-click plotting | ◎ | △ | ◎ | ◎ |
| Interactive plotting commands | ◎ | ◎ | — | — |
| Vertical and time sections | ◎ | ○ | ○ | ○ |
| Wind vectors | ○ | ◎ | ○ | — |
| Calculate derived fields | ◎ | ◎ | △ | — |
| Map projections | ○ (9) | ○ | ◎ (200+) | — |
| Scripted workflows | △ | ◎ | — | — |
| Built-in SSH display without X11 forwarding | ◎ | — | — | — |
| Direct access to public ERA5 on Google Cloud | ◎ | — | — | — |

These ratings describe typical workflows. For example, Viloka can chain commands and export a batch of plots, while GrADS scripts can include loops and conditionals. Panoply can combine two arrays to show a difference, an average or a [vector plot](https://help.marine.copernicus.eu/en/articles/5425471-how-to-explore-copernicus-marine-products-with-panoply).

## Install Viloka on macOS or Linux

For SSH use, install Viloka on your computer and on each data server. Run this command in a terminal on each **macOS (Apple silicon)** or **Linux (x86-64, glibc 2.28 or later)** system.

```sh
curl -fsSL https://github.com/sugtog/viloka/releases/latest/download/get.sh | sh
```

The installer chooses the build for your system, installs `~/.local/bin/vl` and adds its directory to your shell's search path. It needs no administrator privileges and stops if another program uses `vl` on your path or at the install location. **Open a new terminal or reconnect over SSH** for the path change to take effect.

Viloka needs Cairo and FreeType to start. The machine reading the files also needs netCDF-C for NetCDF or ecCodes for GRIB. The machine writing a NetCDF file needs netCDF-C with NetCDF-4 support. The installer does not include these libraries.

Viloka and the installer use your locale to choose a language. They check `LC_ALL`, `LC_MESSAGES` and `LANG` in that order. If the first nonempty value identifies a Japanese locale, they use Japanese. Otherwise they use English, including when the locale is unset or unrecognized. In Viloka, `language ja` and `language en` override the locale.

### Try a public ERA5 example

This example maps air temperature and its horizontal gradient using [ARCO-ERA5](https://github.com/google-research/arco-era5) on Google Cloud. You need an internet connection, but no local data file, dataset registration or Google Cloud account. Run this command in a terminal.

```sh
vl -g era5 t
```

When the temperature map appears, enter this line in the plot window or at the terminal's `vl>` prompt. It selects 850 hPa and maps the magnitude of the horizontal temperature gradient in K m⁻¹.

```text
lev 850; gradient mag
```

A semicolon (`;`) separates Viloka commands on the same line. Use `analysis off` to return to the temperature map.

## Open remote files over SSH

You can open remote files from your laptop or run Viloka after logging in to the server. Both methods work with any supported dataset.

Neither method requires X11 forwarding, and Mac users don't need XQuartz. Viloka uses its own binary protocol to exchange requests and plot data over the SSH connection.

The examples below use ERA5 files. Replace `lab` with your SSH host or alias and use the paths and variable names from your files on the server.

### Open a server file from your laptop

Start Viloka on your laptop to open server files without running `vl setup` or starting a display service. A single file needs just one remote path, for example `vl lab:/data/era5/q.nc`.

You can browse the server's [registered datasets](#register-files-and-set-the-starting-period) without knowing their names or paths. For example, `vl lab: -d` lists only the datasets registered on `lab`. If you're already logged in to the server, run `vl -d` there.

For the wind overlay example, open the three files together from your laptop.

```sh
vl lab:/data/era5/q.nc lab:/data/era5/u.nc lab:/data/era5/v.nc
```

### Start Viloka after logging in with SSH

Use automatic display if you prefer to work in a shell on the server. Run `vl setup` once per server **on your laptop**. It starts a local display service and adds a host entry to `~/.ssh/config`.

In this example, run both lines on your laptop the first time you connect to `lab`. After that, only the second line is needed.

```sh
vl setup lab
ssh lab
```

After you log in, start Viloka **on the server**. This example opens the same three files.

```sh
cd /data/era5
vl q.nc u.nc v.nc
```

### Overlay wind on a humidity map (example)

This example works with either SSH method. It uses pressure-level fields of specific humidity (`q`), eastward wind (`u`) and northward wind (`v`). Keep the SSH connection open.

Select `q` in **Variables & layers**. In the plot window, enter this line and press **Enter** to overlay wind vectors at 850 hPa.

```text
wind u v; lev 850
```

Press **→** to advance one time step and drag to zoom in. To save the map, enter the following command in the plot window. By default, Viloka saves the image on your laptop.

```text
save map.png
```

Press **q** on an empty input line to return to the shell.

### SSH options

- **Files and output.** The `add` file browser starts in Viloka's working directory on the server. Shell commands also run there. For example, `!pwd` prints the server directory. Use `save destination` to switch between your computer and the server.
- **Attach to a waiting session.** If Viloka is waiting for a display, leave it running. In another terminal on your laptop, connect to that session. For example, use `vl attach lab` or `vl attach lab ID`, replacing `ID` with the displayed session ID.
- **Jump hosts.** Use the final server's alias with `ProxyJump`. Only the two endpoints need Viloka.
- **Automatic display requirements.** Your computer needs launchd on macOS or a systemd user service on Linux. The SSH client must support `Match sessiontype`, and the server must allow Unix socket forwarding. If these are unavailable, open the files directly from your laptop.
- **Remove a host entry.** To remove the display setup for one server, use its alias on your laptop, for example `vl setup lab --remove`.

## Open NetCDF, GRIB and GrADS files

Viloka reads NetCDF, GRIB1, GRIB2 and GrADS binary grids. For GrADS, open the `.ctl` file that describes the binary data. Longitude and latitude must each be one-dimensional. GRIB input supports regular latitude–longitude and regular Gaussian grids. Viloka cannot open projected or curvilinear input grids.

Run `vl -d` to browse registered datasets. Type part of a name to filter the list. To see the variables, click a dataset or select it with **↑** or **↓** and press **Enter**. Press **Esc** to go back. If a filter is active, the first press clears it.

In the examples below, `-d` uses a registered name and `-g` selects the built-in Google Cloud source.

| Source | Example shell commands |
|---|---|
| Local files | `vl t.nc`, `vl forecast.grib2` or `vl run.ctl` |
| Files matching a pattern | `vl 'era5_{q,u,v}_*.nc'` |
| Dataset in `~/.config/viloka/data.toml` | `vl -d era5` to choose fields, or `vl -d q,u,v era5` to name them at launch |
| Public ERA5 on Google Cloud | `vl -g era5` for the latest 24 finalized hours, or `vl -g era5 t 2022-12-31T00:00Z..2023-01-01T00:00Z` for a specific interval |
| Registered dataset or cloud data through a server | `vl lab: -d q,u,v era5` or `vl lab: -g era5 t 2022-12-31T00:00Z` |

If **Variables & layers** opens, choose the combination to plot and press **Enter**.

For a list of launch options, use `vl --help` (`vl -h`, `vl help`). The `vl --version` command prints the installed version.

### Add a directory to an open plot

If you started Viloka with file paths, type `add` or choose **Variables & layers → Add a file**. Navigate to a directory and select **Open all data in this directory**. Viloka opens the supported files directly inside it and combines compatible time steps and levels. It skips subdirectories. Over SSH, the browser lists files on the server.

For example, to add all data in `era5/q/` relative to the directory where you started Viloka, enter this line in the plot window.

```text
add era5/q/
```

If you already opened one month, the full series appears as a separate choice so your existing plot keeps its dates. Selecting the same directory again does not add a duplicate.

### Choose variables and times in public ERA5

The built-in Google Cloud source provides hourly ERA5 data on 37 pressure levels at 0.25° resolution. Use `vl -g era5` to choose from 11 variables. For example, `vl -g era5 q,u,v` opens specific humidity and both horizontal wind components. Viloka fetches the data it needs as you explore.

You can choose how much of the record to open. Use `final` for all finalized data or `all` to include provisional data. You can also name fields with `--vars` (or `--var`, `--field`) and specify `--time TIME` or `--range START END`.

### Register files and set the starting period

Register a dataset to open a group of files by name. On the machine that holds the files, edit `~/.config/viloka/data.toml`. If you set `XDG_CONFIG_HOME`, the default is `$XDG_CONFIG_HOME/viloka/data.toml`. Set `VILOKA_DATA_CONFIG` to specify a different file.

In this example, each variable has its own directory except for `u` and `v`, which share yearly wind files. Adapt the root directory, file patterns and variable names to match your files.

```toml
[datasets.era5]
root = "/data/era5"
pattern = "{var}/{var}_????.nc"
names = ["q", "t", "z", "u", "v", "w"]
patterns.u = "wind/wind_????.nc"
patterns.v = "wind/wind_????.nc"
period = ["2018-01", "2018-02"]
```

To open this example dataset, run the following command in a terminal on the machine that holds the files.

```sh
vl -d era5
```

Select a field or enter a formula when prompted. The example opens the first time step of January 2018 through the last time step of February 2018. The `period` setting accepts years, months, dates or timestamps. The alternative form `period = "2018-01..2018-02"` selects the same two months.

For an archive that grows over time, leave the end date open. For example, `period = "1979.."` selects the first available time step on or after January 1, 1979 through the latest one. Reopen the dataset to include new files that match the pattern.

Omit `period` to open the entire record, or enter `period all` during a session to restore it. The climatology calculation can use years outside the starting period.

You can also map a short name to a variable in a file. For example, `variables.u = "ugrd"` lets you refer to the stored field `ugrd` as `u`. To open several file series without registering a dataset, use their paths directly, for example `vl 't/t_????.nc' 'z/z_????.nc' 'wind/wind_????.nc'`.

If files in the same series have inconsistent metadata, check the original source before correcting it in the dataset entry. For example, `units.v = "m s-1"` fills a missing unit and `unit_corrections.v = ["m", "m s-1"]` corrects only the exact label `m`. Neither converts the values. On a grid with edges at tenths of a degree, `bounds_decimals = 1` aligns latitude and longitude bounds that differ from the nominal edges by at most one single-precision rounding step. It leaves grid centers and source files unchanged.

## Plot maps, cross sections and time series

In `axes X Y`, replace `X` and `Y` with the horizontal and vertical axes of the plot. Supply the remaining coordinates in **`lon`, `lat`, `time`, `lev` order**, skipping displayed or absent axes. A single value fixes a coordinate. A range averages over it.

These examples use pressure-level data and the default index base of 1. If the file has no vertical axis, omit the final `850` in the longitude–time example.

| Plot | Example for pressure-level data |
|---|---|
| Longitude–latitude map | `axes lon lat #1 850` at the first time step and 850 hPa |
| Longitude–pressure section | `axes lon lev 5S..5N #1` averaged over the equatorial belt |
| Latitude–pressure section | `axes lat lev 135E #1` along 135°E |
| Time–pressure section | `axes time lev 135E 35N` at a point |
| Longitude–time section (Hovmöller diagram) | `axes lon time 5S..5N 850` averaged from 5°S to 5°N |
| Time–latitude section | `axes time lat 120E..150E 850` averaged from 120°E to 150°E |

You can change the axes without entering the coordinates again. Use `transpose` to swap axes, `log` for a logarithmic vertical axis, `reverse` to reverse time and `axes map` to return to the previous map.

### Plot a point or area-mean time series

Shift-click a point on the map to see its time series at the current level. You can also specify the coordinates and level. For example, `ts 135E 35N 850` plots the series at 135°E, 35°N and 850 hPa.

For an area mean, type `ts area` and drag a rectangle. For example, `ts 120E..150E 5S..5N 850` averages the 850 hPa field over 120°E–150°E and 5°S–5°N at each time step.

### Plot a Hovmöller diagram from a map (example)

This example shows the 20–100 day component of the zonal wind (`u`) at 850 hPa. The Hovmöller diagram spans 70°E–180°E in January and February 2018. Each column shows how the wind averaged over 5°S–5°N changes with time.

Start with a map of daily mean zonal wind. If you're following the demo from the humidity map, use `vars u` to switch fields. Include 300 days on either side of the two months shown so the Lanczos filter has a full window at both ends.

```text
period 2017-03-07 2018-12-25; lev 850; lon 70 180
```

Switch from the map to a longitude–time section. Once time is a plot axis, `time` changes only the visible dates.

```text
axes lon time 5S..5N 850; time 2018-01 2018-02
```

Apply the bandpass filter. Viloka filters the full input period at each grid point before taking the latitude average.

```text
filter time lanczos bandpass 20d 100d
```

Save the filtered diagram as `hov.png`.

```text
save hov.png
```

## Calculate climatologies, anomalies and other fields

To calculate a field, choose **Analysis** from the menu or enter a command at `vl>`. Viloka reuses loaded grids and can run large calculations in parallel when CPU and memory are available. Each row below gives independent examples.

| Task | Example commands and interpretation |
|---|---|
| Climatology and anomalies | `clim` toggles the climatological mean. `anomaly` subtracts that mean from the field. The reference period defaults to 1991–2020 (`baseline 1991 2020`). At each grid point, the mean requires valid values from at least two years for the same month (monthly data), calendar day (daily data) or day and time (subdaily data). `smooth` toggles smoothing for daily climatologies with coverage in all 12 months. `save-clim` saves these settings. |
| Means and integrals | `mean lat 5S..5N` averages over latitude. `mean time #1..#8` averages eight time steps. Pressure-level means use pressure thickness as weights. For specific humidity, `integral lev 1000..500` integrates over pressure in Pa and divides by gravity to give water vapor mass per unit area in kg m⁻². `unit mm` gives the equivalent depth of liquid water. |
| Gradients | `gradient lon` and `gradient lat` give eastward and northward derivatives per meter. `gradient mag` gives the horizontal gradient magnitude. `gradient lev` differentiates per Pa or per meter of height. `gradient time` differentiates per second. |
| Wind diagnostics | `convergence u v` and `divergence u v` give horizontal convergence and divergence. `curl u v` gives the vertical component of relative vorticity. |
| Advection | Choose **Analysis → Advection** or type `advection`. For a single component, use `advection zonal u`, `advection meridional v` or `advection vertical w`. For the combined tendency, use `advection horizontal u v` or `advection 3d u v w`. Viloka suggests matching winds from the dataset or nearby files. You can also add files manually. |
| Resampling | `resample 1d mean` calculates daily means. `resample 1mo sum` adds the sample values in each month. `resample mean` and `resample sum` prompt for the interval. Reset with `resample off`. |
| Accumulation over time | To accumulate a rate, integrate over the actual time interval. For example, `integral time 2022-12-31T00:00Z..2023-01-01T00:00Z` spans 24 hours. With hourly instantaneous values, `integral time #1..#24` spans 23 hours. |
| Filtering | `filter time lanczos bandpass 20d 100d` isolates periods of 20–100 days. `filter space lon butterworth lowpass 1000km` applies a zonal low-pass filter. Choose `lowpass`, `highpass` or `bandpass` for `time`, `space`, `space lon` or `space lat`. Use `filter off time` to clear the time filter or `filter off` to clear all filters. |

Use `analysis off` to clear the current calculation. Repeat `clim` or `anomaly` to turn off the corresponding view.

### Calculate a field from multiple variables

Use the formula editor or enter an expression at `vl>`. Choose **Analysis → Formula** or type `calc` to open the editor. Type or paste an expression, or click variables, constants, functions and operators to insert them at the cursor. **Tab** inserts the selected item. The editor previews the expression as you type. Press **Enter** to calculate the result.

Variables can come from the same file or from different files. Viloka matches times and levels by coordinate and converts recognized units to SI. The horizontal grids must match. Missing values propagate through the expression. You can apply `advection` to the result. Use `calc off` to return to the source field.

| Example | Result |
|---|---|
| `calc speed = sqrt(u^2 + v^2)` | Wind speed from two components in the same file or in separate files |
| `calc MSE = c_p*t + z + L_v*q` | Moist static energy in J kg⁻¹ when `z` is geopotential, as in ERA5. For height in meters, use `g*z` instead of `z`. |
| `calc aXY+bY/Z where a=2,b=0.5` | `2*X*Y + 0.5*Y/Z` for fields `X`, `Y` and `Z` |
| `calc u*dx(q)` | The product of eastward wind and the zonal gradient of specific humidity, also written `calc u∂q/∂x` or `calc u\frac{\partial q}{\partial x}`. This term alone does not include the minus sign in the advective tendency. |
| `calc integral(q,lev,1000,500)` | Water vapor mass per unit area (kg m⁻²) in the 1000–500 hPa layer, equivalent to `calc \int_{500}^{1000} q\,dp/g` on a pressure axis in hPa |

- **Field names and constants.** Exact field names take priority. For example, `T` also denotes `t` if there is no field named `T`. Viloka reads `c_pt2m` as `c_p*t2m` when the product is unambiguous. Use `*` to separate factors, backticks around special names and the displayed `@number` to distinguish duplicate names. The 46 physical constants from `kochi.constants` are available by name, along with `pi` and `e`. Examples include `g`, `c_p`, `R_d` and `L_v` (latent heat of vaporization at 0 °C). If a field is named `g`, use `const.g` for gravity.
- **Operators and functions.** Expressions support `+ - * / ^`, parentheses, `abs`, `sqrt`, `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `exp`, `ln` or `log` (natural logarithm) and `log10`. Logarithms and exponentials take dimensionless arguments. Trigonometric functions use radians. The editor also accepts LaTeX fractions, powers, roots, derivatives and definite integrals.
- **Coordinates and units.** `dx` and `dy` differentiate per meter, `dp` per Pa, `dz` per meter of height and `dt` per second. You can also specify an axis, for example `diff(q,lev)`. A pressure-level `integral` with `lev` uses positive pressure thickness divided by gravity. With `p`, the integral is signed and uses Pa, without dividing by gravity.
- **Advection.** The advective tendency is the negative dot product of velocity and the scalar gradient. In the advection examples, the vertical component `w` must match the vertical coordinate. Use pressure velocity (ω, Pa s⁻¹) on pressure levels and upward velocity (m s⁻¹) on height levels.

### Chain calculations and overlay results

Each gradient, mean or integral uses the result of the previous step. For example, `gradient mag; integral lev 1000..500` integrates the gradient magnitude, which can differ from the gradient magnitude of the integral. To filter the gradient magnitude, calculate it first and then apply the filter.

Viloka keeps the last successful calculation in `ans`, including a formula used for contours. Changing the displayed variable leaves `ans` intact. For example, after computing a gradient, you can return to the original field and use `overlay ans` to draw the gradient as contours. If a calculation fails or you cancel it, the previous result is still available.

In the formula editor, choose **Results** to insert `ans` or a named field. Input names such as `q` always refer to the original variables. If the input contains a variable called `ans`, the editor shows the next available name for the last calculation, for example `ans_`. Display units, color settings and the scale and offset used for plotting do not enter the calculation.

For example, start with a map of specific humidity and matching horizontal wind and pressure velocity. In the plot window, calculate three-dimensional moisture advection and integrate it from 1000 to 500 hPa. The result is a mass tendency per unit area (kg m⁻² s⁻¹).

```text
advection 3d u v w; integral lev 1000..500
```

To overlay the water vapor mass in the same layer (kg m⁻²) as contours, enter the following formula. The shaded field stays unchanged.

```text
overlay calc water = integral(q,lev,1000,500)
```

In the GUI, press **+** and choose **Contour → Contour from a formula**. You can overlay an input variable, a new expression or a named result. In this example, `overlay water` restores the contours after `overlay off`, and `main water` makes the water vapor mass the shaded field.

In another example, `calc qu = q*u` and `calc qv = q*v` define the two horizontal moisture flux components. With matching grids, coordinates and units, `convergence qu qv` computes their convergence and `wind qu qv` overlays the vectors. Supply the eastward component first and the northward component second.

### Keep and combine analysis results

To keep a result for later calculations, choose **Analysis → Name the last result…** or type `name` followed by a variable name. Naming a result leaves the plot unchanged. You can still use that name when the next calculation updates `ans`.

The map example in the demo uses daily mean specific humidity (`q`) and zonal wind (`u`). With the humidity map open and the wind arrows turned off, choose **Analysis → Advection → Zonal advection** to calculate `-u * dx(q)` at each pressure level. Integrate it from 1000 to 100 hPa with weights `dp/g` and keep the resulting tendency (kg m⁻² s⁻¹) as `advx_int`. The equivalent commands are shown below.

```text
advection zonal u; integral lev 1000..100; name advx_int
```

For example, to compare horizontal and vertical moisture advection, start with pressure-level specific humidity `q`, horizontal wind `u` and `v`, and pressure velocity `w`. First calculate the horizontal component and use `name hadv` to keep it.

```text
vars q; advection horizontal u v; name hadv
```

Select `q` again so the vertical component also uses specific humidity as its input.

```text
vars q; advection vertical w; name vadv
```

Add the two components to obtain the three-dimensional advective tendency.

```text
calc total = hadv + vadv
```

To compare the components on the map, shade the horizontal component and draw the vertical component as contours.

```text
main hadv; overlay vadv
```

Names last while the dataset is open in this session. Start a name with a letter or underscore and use letters, digits and underscores. Avoid input names, constants, functions and reserved names. Reusing a name updates that entry without changing earlier calculations. If a file you add contains a variable with the same name, Viloka appends underscores to the saved name until it is unique and shows the new name.

## Save calculated data

Press **Ctrl+S** and choose **NetCDF**, **GRIB2** or **GrADS**. To open the same forms at `vl>`, use `save nc` (or `save netcdf`), `save grib2` or `save ctl` (or `save grads`). **The light gray text in each blank axis field shows which coordinates Viloka will save.** Leave the field blank to use the current view, or enter another range.

Viloka saves every grid point in the selected ranges, in the units shown. When present, both wind components and the contour field are also saved. Map projection, color limits and arrow spacing do not change the exported values.

For example, to save a region of East Asia to one NetCDF file, enter this command with a pressure-level map open. It selects 120°E–150°E and 25°N–55°N, the first eight time steps and levels from 1000 to 700 hPa.

```text
save eastasia.nc region 120 150 25 55 time #1:#8 lev 1000:700
```

| Other examples | What Viloka saves |
|---|---|
| `save result.nc` | The current map, cross section or time series, including any calculations |
| `save field.grib2 lon 170:210 lat 10S:10N` | A map subset crossing the date line. For time averages or accumulations, the input must include interval bounds. |
| `save hov.ctl time 2018-01:2018-02` | The selected two months of a Hovmöller diagram in `hov.ctl` and `hov.dat` |
| `save humidity.nc time 2018-01:2018-02 split month` | Two files named `humidity_201801.nc` and `humidity_201802.nc` |

Changing the export range leaves the plot unchanged. Use `region all` for the entire map. To change a fixed section position or the bounds of a mean or integral, change the calculation first. Over SSH, `save destination` switches between your computer and the server.

For data with a time axis, **Split** defaults to **None**, which creates one dataset. To split the output by the timestamps in the data, click **Yearly**, **Monthly** or **Daily**, or use **←** and **→** on the Split row.

The equivalent command options are `split year`, `split month` or `split day`. Viloka adds `_YYYY`, `_YYYYMM` or `_YYYYMMDD` before the extension. Calculations use the same input period across file boundaries. GrADS output includes a descriptor and a binary file for each period.

- **NetCDF** is the most flexible choice for further analysis. Viloka writes losslessly compressed NetCDF-4 with CF coordinates, units, missing values and processing history.
- **GRIB2** requires a regular latitude–longitude grid and Gregorian timestamps. Viloka uses lossless packing where possible, including CCSDS compression when supported. It uses IEEE floating-point values if integer packing would lose precision in the tested readers. Fields without a matching standard parameter and unit use local identifiers. Other readers may ignore the names and units recorded in the local use section. For example, use `unit native` to keep specific humidity in kg kg⁻¹ when that is the input unit.
- **GrADS** uses a text descriptor and a little-endian, uncompressed 32-bit binary file for direct access. Keep both files together. Use a filename without spaces and a regular time axis on whole minutes.

## Commands and shortcuts

Press **Enter** on an empty line or right-click the plot to open the menu (`menu`). Type `help` for actions available in the current view. Open a group directly with `view`, `map`, `plot`, `sections`, `analysis` or `prefs`. Use `language en` or `language ja` to switch the interface language.

### Keyboard shortcuts

These shortcuts apply when the command line is empty.

| Keys | Action | Keys | Action |
|---|---|---|---|
| **Ctrl+O** / **+** | Variables (`vars`) / layers (`layers`) | **Ctrl+S** | Export (`save`) |
| **Ctrl+T** / **Ctrl+E** | Time (`time`) / level (`lev`) | **Ctrl+G** | Projection (`proj`) |
| **Ctrl+X** / **Ctrl+Y** | Axes (`axes`) / time series (`ts`) | **Ctrl+W** | Reset extent (`world`) |
| **Ctrl+Q** / **Ctrl+R** | Colormap (`cmap`) / range (`range`) | **Ctrl+U** | Units (`unit`) |
| **Ctrl+C** / **Ctrl+A** | Climatology (`clim`) / anomaly (`anomaly`) | **Space** | Play or pause (`play`) |
| **Ctrl+B** / **Ctrl+F** | Previous / next view (`back`, `forward`) | **c** | Restore the initial plot |
| **← →** / **↑ ↓** | Step through time / levels, or move the reference line on a displayed axis | **q** / **Ctrl+D** | Quit |

**Ctrl+C interrupts an operation in progress.** It toggles climatology only at an idle, empty prompt. During startup, **Esc** or **q** also cancels opening the file.

### Mouse and window controls

- **Zoom and inspect.** Drag to zoom. Hover to read values. Click to pin a point, move it with the arrow keys and press **Enter** for its time series. **Shift+click** opens the series directly. Hold an arrow key to repeat. **Esc** cancels a selection or clears a reference line.
- **Step through time and levels.** Click the time, level or colorbar to change it. Scroll to step through time, or scroll over the level label to change levels. Confirm the time slider with **Enter**. The level slider applies on release.
- **Resize and close the window.** Outside full screen, use **Cmd** or **Ctrl** with **+**, **=** or **−** to resize. On macOS, **Ctrl+click** opens the context menu and **Cmd+W** or **Cmd+Q** closes the window. On Linux, **Super+W** or **Super+Q** closes the window unless your desktop environment reserves the shortcut.

### Command reference

The examples in this reference are independent. Substitute your own variable names, coordinates, filenames and display settings. Index examples use the default starting index of 1.

<details>
<summary>Coordinates, playback and time series</summary>

| Task | How it works | Examples |
|---|---|---|
| Coordinates and indices | `plev` is an alias for `lev`. Indices start at 1 by default (`index 1`). Use `index 0` for zero-based indexing. Negative indices count from the end. | On a map, `lev 850` selects 850 hPa. `time latest` and `time #-1` select the last time step. |
| Endpoints | Use the keywords for the axis in question. A displayed longitude or latitude axis needs a range. On a section, one value can set a fixed coordinate. | `first` / `last`, `min` / `max`, `earliest` / `latest`, `westernmost` / `easternmost`, `southernmost` / `northernmost`, `bottom` / `top` |
| Ranges | Separate the endpoints with `..`, `:` or `~`. Either endpoint can be omitted. A year or month on its own selects the first available step in that period. | `time #100:` starts at step 100. `time :#500` ends at step 500. `lon all` restores all longitudes. `time 2018-01` selects the first step in January 2018. |
| Plot extent | `fit` fits the map to the grid. `zoom` sets section or time series bounds. `world` resets the extent. | `lon 120 150; lat 25 55` and `region 120 150 25 55` select the same area. |
| Time range and data period | A `time` range zooms a time axis or limits playback on a map. `time all` resets it. `period` changes the input period even on a time axis. `period all` restores the full record. | `time 2010 2020` covers the first available step of 2010 through the last of 2020. |
| Playback and preloading | Set the interval and speed, then press **Space** to play. On eligible unfiltered PlateCarree maps of public ERA5, you can preload up to 240 frames. | `playback #1 #8 5fps` sets steps 1–8 at five frames per second. `buffer 60` preloads up to 60 frames forward and `buffer -60` up to 60 backward. |
| Points and time series | `inspect` selects a point by coordinates. `ts here` uses the last point inspected. `ts point` starts a click selection and `ts area` a drag selection. While selecting, press **Enter** to type coordinates or right-click to cancel. | For direct entry use `ts coords` (alias `coords`). See [time series examples](#plot-a-point-or-area-mean-time-series). |

</details>

<details>
<summary>Variables, layers, maps and colors</summary>

| Task | How it works | Examples |
|---|---|---|
| Data selection | `datasets` lists registered datasets. For file inputs, `add` opens a file browser. `details` shows metadata. | `vars q`, `vars u v` and `vars q u v` select a scalar, wind alone or both. |
| Calculated fields | Use `ans` for the last calculation. Keep a result with `name` or assign a name in `calc`. The two examples are independent. | `gradient lon; calc u*ans` multiplies the zonal gradient by the eastward wind. `calc u*q; integral lev 1000..500` integrates the zonal moisture flux. |
| Layers | In `layers`, choose whether to interpolate mismatched horizontal grids. `overlay off` removes contours and `wind off` removes vectors. | `main q` selects specific humidity. `overlay u` adds contours, `overlay calc` opens the contour formula editor and `wind u v` adds arrows. |
| Plot style | Choose filled contours, a colored mesh or contour lines. For contour labels, click the switch or press **← →**. | `style contourf`, `style pcolormesh` or `style contour`. `contour 0.7 blue off` sets line width and color and hides the labels. |
| Vectors | Set spacing, length and color. On a vertical section, pair the horizontal component along the section with vertical velocity (`w`). | `vector 25 1.5 blue`. Use `wind u w` on longitude–level sections or `wind v w` on latitude–level sections. `vector vertical 2` doubles the vertical scale. |
| Map and land mask | Choose among nine projections with `proj`. `center` sets projection parameters. Use `land on` or `land off` for the land mask. | `proj robinson` selects the Robinson projection. `land #333333` sets the mask color. |
| Grid lines and tick labels | Grid lines and tick labels can be toggled independently on any plot. Click the line or label switch to toggle it. `grid default` edits defaults and `grid save` saves the current settings. | `grid on 1 blue off` draws blue grid lines one pixel wide and hides the tick labels. |
| Colormap | Hover or press **↑ ↓** to preview. Use **Space** or the reverse button to flip the colors, then click or press **Enter** to apply. `palette` saves the choice for this variable and quantity. | Try `cmap viridis`, `cmap BrBG`, `cmap tarn` or `cmap PiYG`. Use `cmap reverse` to reverse the colors and `cmap auto` to restore automatic selection. |
| Color scale | `scale` opens the manual form. `range auto` restores automatic levels. `range region` uses the current region, `range exact` scans all times and `range levels` toggles a common scale across levels. `autorange on` and `autorange off` control rescaling on zoom. | `range -3.5 3.5 0.5` sets the limits and interval. When zero is an interior boundary, the two adjacent intervals form one white band. |
| Units and scaling | Use `unit interval` for the time span of an energy–flux conversion. Arithmetic scaling applies after unit conversion. `math reset` clears it. | `unit C`, `unit native` or `unit auto` select Celsius, input units or automatic conversion. `math 2 -1` displays 2x − 1. |

</details>

<details>
<summary>Commands, menus and text editing</summary>

- Type a command and press **Enter** (**Ctrl+M** in a terminal). Join commands with `;` or `|`. Put any command that opens a form last. A leading `!` sends the rest of the line to the shell. In the window, scroll through shell output with the wheel, **↑ ↓**, **Page Up/Down** or **Home/End**. Press **Esc** to close it.
- **Tab** and **Shift+Tab** cycle completions. **Ctrl+P** and **Ctrl+N** browse history or move through suggestions. **↑ ↓** do the same while typing. **Esc** or **Ctrl+C** cancels input.
- Type to narrow a menu, or scroll to browse. In a time or level list, type a value or `#index` and press **Enter**. Use **↑ ↓**, **Tab**, **Shift+Tab** or **Ctrl+P/N** to move and **Enter** or a click to choose. Use a listed shortcut or `:N` where shown. With an empty search, **← →** go back or select. **Esc** clears the search or goes back. Right-click to go back, click outside to dismiss an optional panel, or press **Ctrl+C** to close menus.
- In `add`, select a path with **↑ ↓**, complete it with **Tab** and open it with **Enter** or a click. In `details`, click a variable tab, use **Tab** or **Shift+Tab**, or press **← →** with an empty search. For large reads, select the confirmation row with **↓** and press **Enter**.
- While editing, use **← →** or **Ctrl+B/F** to move, **Home/End** or **Ctrl+A/E** for the ends, **Backspace** to erase left and **Delete** or **Ctrl+D** to erase right. In a command, **Ctrl+W** deletes the previous word. **Ctrl+U** clears to the start or clears a form field. **Ctrl+Q** clears to the end. Paste in the window with **Cmd+V** on Mac, **Ctrl+V** on Linux or **Shift+Insert**.

</details>

<details>
<summary>Export, saved views and preferences</summary>

| What to save | How it works | Example commands |
|---|---|---|
| Grid values | Press **Ctrl+S** and select [NetCDF, GRIB2 or GrADS](#save-calculated-data). | `save result.nc` |
| Images | Open a form with `save png` or `save pdf`, or specify a filename. | `save map.png`, `save section.pdf` |
| Animations | Install FFmpeg for video and GIF export. `save gif` opens the GIF form. | `save h264 wind.mp4`, `save h265 wind.mp4`, `save wind.gif` |
| Separate images | `batch` accepts time or level ranges, PNG or PDF and an output directory. | `batch time #1 #8 png` saves one PNG per time step. |

- **Export settings.** Use `save theme dark` or `save theme light` for the current export background. For future exports, use `save default theme light` or `save default theme dark` and `save default destination local` or `save default destination remote`.
- **Output size and format.** `defaults` controls width, resolution, movie size and frame rate. Choose `codec h264`, `codec h265` or `codec gif`.
- **Saved views and preferences.** `views` saves or reopens named plot settings. `prefs` includes `theme system`, `theme light`, `theme dark`, language and indexing.
- **Statistics and disk cache.** `stats` recalculates statistics. `prepare` precomputes ranges for all levels. Set the cloud disk cache limit with `cache 512m`, `cache 1g`, `cache 2g`, `cache 5g`, `cache 10g` or `cache off`.
- **Optional shell commands.** Add `--dry-run` to preview changes without applying them, for example `vl setup lab --dry-run`, `vl update --dry-run` or `vl uninstall --dry-run`. This also works when removing a host entry.

</details>

## Update or uninstall

To update Viloka, run this command in a terminal on your computer and on each server.

```sh
vl update
```

**Uninstalling Viloka also deletes settings, dataset registrations, command history, saved views and caches by default.** To keep these for a future installation, use `vl uninstall --keep-data`. Both options remove the local SSH display setup and leave your input data, exported files and any shared PATH entry in place.

If you used the installer, close Viloka on the target machine and run this command in its terminal.

```sh
vl uninstall
```

## License and credits

Viloka is distributed under the [MIT License](LICENSE). See [NOTICE.md](NOTICE.md) for third-party credits, including attribution for [ERA5 accessed through Google Cloud](NOTICE.md#era5-data-accessed-through-google-cloud).

Parts of Viloka were developed with assistance from OpenAI Codex.
