![Viloka](assets/banner.png)

[日本語](README.ja.md)

**Viloka** (pronounced *vee-LOH-kah*) is a fast, lightweight NetCDF and GRIB viewer for macOS and Linux. Use it for a **quick look at gridded weather, climate and ocean data** in your own files, including GrADS binary grids.

A temperature map shows where it's warm. To see where it's unusually warm for the time of year, open a record covering the reference period and type `anomaly`. You can also filter a time series, plot a horizontal gradient or calculate moisture advection. Check these fields in the same window before deciding what to analyze in depth.

Open files locally or **over SSH**. The server reads remote files, runs the calculations and sends plotting data to your laptop. Use the GUI, keyboard shortcuts and Unix-style commands without copying the dataset first or setting up X11 forwarding.

**No files of your own?** [Try ERA5 directly from Google Cloud](#try-viloka-without-local-data). The demo shows another workflow using daily ERA5 files on an SSH server. Loading and calculation times are shortened.

[Install](#install-viloka-on-macos-or-linux) · [SSH](#open-remote-files-over-ssh) · [Data sources](#open-netcdf-grib-and-grads-files) · [Plot examples](#maps-vertical-cross-sections-and-time-series) · [Calculations](#climatology-anomalies-and-other-calculations) · [Save data](#save-calculated-data) · [Commands and shortcuts](#commands-and-shortcuts)

![Open daily ERA5 files over SSH, overlay wind on specific humidity, plot a vertical integral and anomalies, then switch from the map to a Hovmöller diagram, filter it, save it and inspect a time series.](assets/demo/en.gif)

## Features

- **Choose any two available axes.** Combine longitude, latitude, time and vertical level to draw a map, a vertical cross section or a Hovmöller diagram. Drag to zoom, or Shift-click a point on the map for its time series.
- **Calculate a field in one step.** Use `gradient mag` to locate sharp temperature contrasts. With matching winds loaded, `advection horizontal u v` maps horizontal advection of the selected field. For specific humidity, `integral lev 1000..500` maps the water vapor content of the 1000–500 hPa layer in kg m⁻². You can combine variables from separate files without saving intermediate results.
- **Switch between mouse and keyboard.** To plot a departure from climatology, choose **Analysis → Anomaly**, press **Ctrl+A** or type `anomaly`. Enter commands in the plot window or at the terminal's `vl>` prompt.
- **Control the color scale.** Viloka chooses a colormap for the variable and sets the range and interval from the data. Anomalies use a diverging scale centered on zero. Change the palette, set your own limits and interval, or let the scale follow the region as you zoom.

### Viloka, Panoply, Ncview or GrADS?

Viloka is especially useful for checking a derived field on a remote server. GrADS stands out for scripted analyses, Panoply for map projections and remote catalogs, and Ncview for stepping through NetCDF files in X11.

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

These qualitative ratings reflect common workflows. Viloka supports command chains and batch export. GrADS has a scripting language with loops and conditionals. Panoply can combine two arrays to show a difference, an average or a [vector plot](https://help.marine.copernicus.eu/en/articles/5425471-how-to-explore-copernicus-marine-products-with-panoply).

## Install Viloka on macOS or Linux

Run this line in a terminal on **macOS (Apple silicon)** or **Linux (x86-64, glibc 2.28 or later)**. For SSH, install Viloka on your laptop and on each data server.

```sh
curl -fsSL https://github.com/sugtog/viloka/releases/latest/download/get.sh | sh
```

The installer selects the build, installs `~/.local/bin/vl` and adds the directory to your shell's search path. It needs no administrator privileges and stops if another program already uses `vl` on your path or at the install location.

Viloka requires Cairo and FreeType to start. The machine reading the files also needs netCDF-C for NetCDF or ecCodes for GRIB. To export NetCDF, the machine writing the file needs netCDF-C with NetCDF-4 support. The installer does not include these libraries.

**Open a new terminal or reconnect over SSH** to use `vl`. To open a local file, run `vl t.nc`.

The installer and Viloka check `LC_ALL`, `LC_MESSAGES` and `LANG` in that order. They use Japanese if the first nonempty value identifies a Japanese locale. They use English otherwise, including when the locale is unset or unrecognized. In Viloka, `language ja` and `language en` override this choice.

### Try Viloka without local data

Run this in a terminal with an internet connection to plot air temperature from the public [ARCO-ERA5 dataset](https://github.com/google-research/arco-era5) on Google Cloud. No local data file, dataset registration or Google Cloud account is required.

```sh
vl -g era5 t
```

Once the map appears, enter `lev 850` in the window to view the 850 hPa level. Then enter `gradient mag` to map the magnitude of the horizontal temperature gradient in K m⁻¹. Use `analysis off` to return to temperature.

## Open remote files over SSH

Choose either workflow below. Replace `lab` with your SSH host or alias and the example paths with your files. The examples use ERA5, but the same commands work with other datasets on supported grids. Use the variable names in your files.

### Open a server file from your laptop

Run `vl lab:/data/era5/q.nc` on your laptop to open a remote NetCDF file in a local window. This works without `vl setup` or a background display service. For the wind example below, open all three files together.

```sh
vl lab:/data/era5/q.nc lab:/data/era5/u.nc lab:/data/era5/v.nc
```

### Start Viloka after logging in with SSH

For automatic display, run `vl setup` **on your laptop** once per server, then log in. Setup starts a local display service and adds a host-specific entry to `~/.ssh/config`.

```sh
vl setup lab
ssh lab
```

**On the server**, open the same three files.

```sh
cd /data/era5
vl q.nc u.nc v.nc
```

### Overlay wind on a humidity map

Both workflows above open specific humidity (`q`) and the eastward and northward wind components (`u`, `v`) on pressure levels. Keep the connection open. Type commands in the plot window or at the `vl>` prompt and press **Enter**.

1. Select `q` in the window, then type `wind u v` to overlay wind vectors.
2. Type `lev 850` to select 850 hPa. Press **→** to step forward in time.
3. Drag over a region to zoom in. Enter `save map.png` to save the result. The default destination is your laptop.
4. Press **q** on an empty line to return to the shell.

### SSH options

- **Files and output.** `add` browses the server from the directory where you started Viloka. `!pwd` and other shell commands run on the server. `save destination` switches the output location between laptop and server.
- **Already logged in.** If Viloka is waiting for a display, leave it running. In another terminal on your laptop, run `vl attach lab` or `vl attach lab ID` using the displayed session ID.
- **Jump hosts.** Use the final server's alias with `ProxyJump`. Only the two endpoints need Viloka.
- **Automatic display.** This requires launchd on macOS or a systemd user service on Linux, an OpenSSH client with `Match sessiontype` and a server that allows Unix socket forwarding. If unavailable, open the file directly from your laptop.
- **Manage setup.** Run `vl setup lab --remove` on the laptop to remove the entry. Add `--dry-run` to either setup command to preview changes.

## Open NetCDF, GRIB and GrADS files

Viloka reads NetCDF files, GRIB1 and GRIB2 messages, and GrADS grid files (open the `.ctl` descriptor for the binary data). Longitude and latitude must each be one-dimensional. GRIB input supports regular latitude–longitude and regular Gaussian grids. Projected and curvilinear input grids are unsupported.

| Source | Run in the shell |
|---|---|
| Local files | `vl t.nc`, `vl forecast.grib2` or `vl run.ctl` |
| Several files matching a pattern | `vl 'era5_{q,u,v}_*.nc'` |
| Dataset registered in `~/.config/viloka/data.toml` | `vl -d era5` to choose fields, or `vl -d q,u,v era5` |
| Public ERA5 pressure-level data on Google Cloud | `vl -g era5` for the latest 24 finalized hours, or `vl -g era5 t 2022-12-31T00:00Z..2023-01-01T00:00Z` |
| Dataset or cloud access through a server | `vl lab: -d q,u,v era5` or `vl lab: -g era5 t 2022-12-31T00:00Z` |

### Choose variables and times in public ERA5

The built-in Google Cloud source is specific to ERA5. Run `vl -g era5` to choose from 11 hourly variables on 37 pressure levels at 0.25° resolution, or `vl -g era5 q,u,v` to open specific humidity and wind. Viloka fetches the data it needs as you explore.

Use `final` for the finalized record or `all` to include provisional data. You can also name fields with `--vars` (or `--var`, `--field`) and specify `--time TIME` or `--range START END`.

Run `vl --help` (`vl -h`, `vl help`) for launch options or `vl --version` for the installed version.

### Register files and set the opening period

On the machine that holds the data, add a table to `~/.config/viloka/data.toml` (the default location). Here each variable has its own directory, except that `u` and `v` share the same yearly wind files.

```toml
[datasets.era5]
root = "/data/era5"
pattern = "{var}/{var}_????.nc"
names = ["q", "t", "z", "u", "v", "w"]
patterns.u = "wind/wind_????.nc"
patterns.v = "wind/wind_????.nc"
period = ["2018-01", "2018-02"]
```

Run `vl -d era5` to choose a field or enter a formula. The example opens January and February 2018, including the last time step in February. Use years, months, dates or timestamps. You can also write `period = "2018-01..2018-02"`. Omit `period` to open the entire record. In a session, `period all` restores the full record. Climatologies can use years outside the opening period.

To map a short name to a name in the file, use an entry such as `variables.u = "ugrd"`. You can also open several series directly, for example `vl 't/t_????.nc' 'z/z_????.nc' 'wind/wind_????.nc'`.

## Maps, vertical cross sections and time series

Use `axes X Y` to choose the horizontal and vertical axes of the plot. For example, `axes lat lev 135E #1` draws a north–south vertical cross section along 135°E at the first time step.

Supply the remaining coordinates in **`lon`, `lat`, `time`, `lev` order**, skipping displayed or absent axes. A single value fixes a coordinate. A range averages over it. Omit the final `850` in the longitude–time example if the file has no level axis.

| Plot | Example for pressure-level data |
|---|---|
| Longitude–latitude map | `axes lon lat #1 850` at the first time step and 850 hPa |
| Longitude–pressure section | `axes lon lev 5S..5N #1` averaged over the equatorial belt |
| Latitude–pressure section | `axes lat lev 135E #1` along 135°E |
| Time–pressure section | `axes time lev 135E 35N` at a point |
| Longitude–time section (Hovmöller diagram) | `axes lon time 5S..5N 850` averaged from 5°S to 5°N |
| Time–latitude section | `axes time lat 120E..150E 850` averaged from 120°E to 150°E |

Use `transpose` to swap axes, `log` for a logarithmic vertical axis, `reverse` to reverse time and `axes map` to return to the previous map.

### Plot a point or area-mean time series

Shift-click a point on a map for its time series at the current level. To specify the point and level, enter `ts 135E 35N 850` for 135°E, 35°N and 850 hPa. For an area mean, type `ts area` and drag a rectangle, or enter `ts 120E..150E 5S..5N 850`.

### Turn a map into a Hovmöller diagram

Start with a map of daily mean specific humidity on pressure levels. This example needs data from 7 March 2017 through 25 December 2018. In the demo, **Ctrl+A** switches from anomalies back to specific humidity. If wind vectors are still visible, enter `wind off`.

Enter the commands below in the plot window. The `axes` command turns the map into a longitude–time section at 850 hPa, averaging over 5°S–5°N at each longitude from 30°E to 210°E.

Here `period` selects the input for the 20–100 day Lanczos bandpass filter. Once time is a plot axis, `time` narrows the **display** to January–February 2018 while retaining 300 days of data on each side for the filter.

```text
period 2017-03-07 2018-12-25
lon 30 210
axes lon time 5S..5N 850
time 2018-01 2018-02
filter time lanczos bandpass 20d 100d
save hov.png
```

## Climatology, anomalies and other calculations

Choose **Analysis** from the menu or enter a command at `vl>`. The examples are independent. Use `analysis off` to clear the calculation. Viloka reuses loaded grids and can run large calculations in parallel when resources permit.

| Task | Examples |
|---|---|
| Climatology and anomalies | `clim` toggles the climatological mean. `anomaly` subtracts it from the field. `baseline 1991 2020` sets the reference years (the default). Each grid point needs valid data in at least two years. `smooth` toggles daily climatology smoothing. `save-clim` saves these settings. |
| Average or integrate | `mean lat 5S..5N`, `mean time #1..#8`, `integral lev 1000..500`. Pressure-level means use layer thickness as weights. For specific humidity, Viloka integrates with pressure in Pa and divides by gravity to give water mass per unit area in kg m⁻². Use `unit mm` for equivalent water depth. |
| Gradients | `gradient lon` and `gradient lat` give eastward and northward derivatives per meter. `gradient mag` gives the horizontal magnitude. Use `gradient lev` or `gradient time` for vertical or time derivatives. |
| Wind diagnostics | `convergence u v` and `divergence u v` give horizontal convergence and divergence. `curl u v` gives the vertical component of relative vorticity. |
| Advection | Choose **Analysis → Advection** or type `advection`. For the current scalar, use `advection horizontal u v`, `advection vertical w` or `advection 3d u v w`. Viloka offers matching winds to load from the dataset or nearby files. You can also add files manually. |
| Resampling | `resample 1d mean` takes daily means. `resample 1mo sum` adds sample values by month. `resample mean` and `resample sum` prompt for an interval. Reset with `resample off`. |
| Time integration | To accumulate a rate, integrate over the actual time interval. For example, `integral time 2022-12-31T00:00Z..2023-01-01T00:00Z` spans 24 hours. For instantaneous hourly data, `integral time #1..#24` spans 23 hours. |
| Filtering | `filter time lanczos bandpass 20d 100d` or `filter space lon butterworth lowpass 1000km`. Choose `lowpass`, `highpass` or `bandpass` for `time`, `space`, `space lon` or `space lat`. Use `filter off time` to clear the time filter or `filter off` to clear all filters. |

### Calculate a field from multiple variables

Choose **Analysis → Formula** or type `calc`. Type or paste an expression, or click variables, constants, functions and operators to insert them at the cursor. **Tab** inserts the selected item. Check the preview and press **Enter**. The same expressions work at the `vl>` prompt.

| Example | Result |
|---|---|
| `calc speed = sqrt(u^2 + v^2)` | Wind speed from two components in the same file or in separate files |
| `calc MSE = c_p*t + z + L_v*q` | Moist static energy in J kg⁻¹ when `z` is geopotential, as in ERA5. For height in meters, use `g*z` instead of `z`. |
| `calc aXY+bY/Z where a=2,b=0.5` | `2*X*Y + 0.5*Y/Z` for fields `X`, `Y` and `Z` |
| `calc u*dx(q)` | The same product as `calc u∂q/∂x` or `calc u\frac{\partial q}{\partial x}` |
| `calc integral(q,lev,1000,500)` | Water vapor in the 1000–500 hPa layer, equivalent to `calc \int_{500}^{1000} q\,dp/g` on a pressure axis in hPa |

Viloka matches times and levels by coordinate and requires the same horizontal grid. It converts recognized units to SI and evaluates the formula before resampling, climatologies and filters. Missing values propagate. You can apply `advection` to the result. Use `calc off` to return to the source field.

- **Names.** Exact field names take priority. `T` also denotes `t` if there is no field named `T`. `c_pt2m` means `c_p*t2m` if the product is unambiguous. Use `*` to separate factors, backticks around special names and the displayed `@number` to distinguish duplicate names. All 46 constants from `kochi.constants` are available by name. Common symbols include `g`, `c_p`, `R_d` and `L_v` (vaporization at 0 °C). Use `const.g` if a field is named `g`.
- **Functions.** Use `+ - * / ^`, parentheses, `abs`, `sqrt`, `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `exp`, `ln` or `log` (natural logarithm) and `log10`. Use dimensionless arguments for logarithms and exponentials. Trigonometric functions use radians. The formula editor also accepts LaTeX fractions, powers, roots, derivatives and definite integrals.
- **Coordinates and units.** `dx` and `dy` differentiate per meter, `dp` per Pa, `dz` per meter of height and `dt` per second. You can also use `diff(q,lev)`. Pressure-level `integral` with `lev` uses positive pressure thickness divided by gravity. With `p`, the integral is signed and uses Pa, without dividing by gravity. Advection is the negative wind–gradient product. Its vertical term uses pressure velocity on pressure levels and upward velocity on height levels.

## Save calculated data

Press **Ctrl+S** and choose **NetCDF**, **GRIB2** or **GrADS**. You can also type `save nc`, `save grib2` or `save ctl` to open a form. **The light gray text in each blank axis field shows which coordinates Viloka will save.** Leave the field blank to use the current view, or type a different range.

Viloka saves every grid point in the selected ranges, including the full wind components and any contour overlay, in the units shown. Map projection, color limits and arrow spacing do not change the exported values.

| Example | What Viloka saves |
|---|---|
| `save result.nc` | The current map, cross section or time series, including any calculations |
| `save eastasia.nc region 120 150 25 55 time #1:#8 lev 1000:700` | One dataset covering 120–150°E and 25–55°N, the first eight time steps and levels from 1000 to 700 hPa |
| `save field.grib2 lon 170:210 lat 10S:10N` | A map subset crossing the date line |
| `save hov.ctl time 2018-01:2018-02` | The selected two months of a Hovmöller diagram in `hov.ctl` and `hov.dat` |
| `save humidity.nc time 2018-01:2018-02 split month` | Two files named `humidity_201801.nc` and `humidity_201802.nc` |

The export range leaves the plot unchanged. Use `region all` for the entire map. To change a fixed section position or the bounds of a mean or integral, change the calculation first. Over SSH, `save destination` switches between your computer and the server.

**Split** defaults to **None** (one dataset). To group files by the timestamps in the data, click **Yearly**, **Monthly** or **Daily**, or use **←** and **→** on the Split row. The equivalent commands use `split year`, `split month` or `split day`. Viloka adds `_YYYY`, `_YYYYMM` or `_YYYYMMDD` before the extension. Calculations use the same input period across file boundaries. Each GrADS period gets a matching pair of files.

- **NetCDF** is the most flexible choice for further analysis. Viloka writes losslessly compressed NetCDF-4 with CF coordinates, units, missing values and processing history.
- **GRIB2** requires a regular latitude–longitude grid and Gregorian timestamps. Time averages and accumulations need known interval bounds. Viloka uses lossless packing where possible, including CCSDS compression when supported. Fields without a matching standard parameter and unit use local identifiers. Viloka preserves their names and units in the local section, which other readers may ignore. Use `unit native` to keep specific humidity in kg kg⁻¹ when that is the input unit.
- **GrADS** uses a text descriptor and a little-endian, uncompressed 32-bit binary file for direct access. Keep both files together. Use a filename without spaces and a regular time axis on whole minutes.

## Commands and shortcuts

Press **Enter** on an empty line or right-click the plot for `menu`. Type `help` for actions available in the current view. Open a group directly with `view`, `map`, `plot`, `sections`, `analysis` or `prefs`. Use `language en` or `language ja` to switch interface language.

### Keyboard shortcuts

Use these keys when the command line is empty.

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

- **Drag** to zoom. **Hover** to read values. **Click** to pin a point, move it with the arrow keys and press **Enter** for its time series. **Shift+click** opens the series directly. Hold an arrow key to repeat. **Esc** cancels a selection or clears a reference line.
- Click the time, level or colorbar to change it. Scroll to step through time, or scroll over the level label to change levels. Confirm the time slider with **Enter**. The level slider applies on release.
- Outside full screen, use **Cmd** or **Ctrl** with **+**, **=** or **−** to resize the window. On macOS, **Ctrl+click** also opens the context menu. **Cmd+W** or **Cmd+Q** closes the window (**Super+W** or **Super+Q** on Linux).

### Command reference

<details>
<summary>Coordinates, playback and time series</summary>

| Task | Commands |
|---|---|
| Select coordinates | `lev 850` (`plev` is an alias), `time latest`, `time #-1`. Use `index 0` or `index 1` (default) to choose the first index. Negative indices count from the end. |
| Select endpoints | `first` / `last`, `min` / `max`, `earliest` / `latest`, `westernmost` / `easternmost`, `southernmost` / `northernmost`, `bottom` / `top`. On a displayed longitude or latitude axis, specify a range. A single value selects a fixed coordinate on a section. |
| Specify ranges | Use `..`, `:` or `~` with either end optional, as in `time #100:`, `time :#500` or `lon all`. `time 2018-01` selects the first step of that month. `time 2010 2020` runs from the first available step of 2010 through the last of 2020. |
| Set the extent | `lon 120 150; lat 25 55` or `region 120 150 25 55`. `fit` fits a map to the grid. `zoom` selects section or series bounds. `world` resets the extent. |
| Set the period | A `time` range zooms a time axis or limits playback on a map. `time all` resets it. `period` changes the data subset even on a time axis. `period all` restores the full record. |
| Play frames | `playback #1 #8 5fps` sets the interval and speed. On eligible unfiltered PlateCarree maps of public ERA5, `buffer 60` or `buffer -60` preloads up to 60 frames forward or backward (limit 240). |
| Inspect and plot | `inspect` selects a point by coordinates. `ts here` uses the last point inspected. `ts point` starts a click selection and `ts area` a drag selection. While selecting, press **Enter** to type coordinates or right-click to cancel. You can also use `ts coords` (alias `coords`). See [time series examples](#plot-a-point-or-area-mean-time-series). |

</details>

<details>
<summary>Variables, layers, maps and colors</summary>

| Task | Commands |
|---|---|
| Choose data | `datasets` lists registered datasets. For file inputs, `add` opens a file browser. `details` shows metadata. `vars q`, `vars u v` and `vars q u v` select a scalar, wind alone or both. |
| Combine fields | `main q` changes the main field. `overlay u` adds contours and `wind u v` adds arrows. Use `overlay off` and `wind off` to remove them. In `layers`, choose whether to interpolate mismatched horizontal grids. |
| Style the plot | `style contourf`, `style pcolormesh` or `style contour`. For visible contours, `contour 0.7 blue off` sets width, color and labels. Click the label field or use **← →** to toggle it. |
| Draw vectors | With wind active, `vector 25 1.5 blue` sets spacing, length and color. Use `wind u w` on longitude–level sections or `wind v w` on latitude–level sections if `w` is vertical velocity. `vector vertical 2` doubles the vertical scale. |
| Set map options | Choose among nine projections with `proj`, for example `proj robinson`. `center` sets projection parameters. Use `land on`, `land off` or `land #333333` for the land mask. |
| Set grid lines | `grid on 1 blue off` sets lines, width, color and labels on any plot. Click the line or label switch to toggle it. `grid default` edits defaults and `grid save` saves the current settings. |
| Set colors | `cmap viridis`, `cmap reverse`, `cmap auto`. In the chooser, hover or use **↑ ↓** to preview, **Space** or the reverse button to flip the colors, then click or press **Enter** to apply. `palette` saves the choice for this variable and quantity. |
| Set the scale | `range -3.5 3.5 0.5` sets limits and step. `scale` opens the manual form. An interior boundary at zero merges the two adjacent intervals into one white band. `range auto` restores automatic levels. `range region` uses the current region, `range exact` scans all times and `range levels` toggles a common scale across levels. `autorange on` or `autorange off` controls rescaling on zoom. |
| Set units | `unit C`, `unit native` or `unit auto`. Use `unit interval` to specify the time span for energy–flux conversions. `math 2 -1` displays 2x − 1 after conversion. `math reset` clears the transformation. |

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

- **Save calculated values.** Choose [NetCDF, GRIB2 or GrADS](#save-calculated-data) with **Ctrl+S**, or type `save result.nc` to save the grid in view.
- **Save a plot.** Use `save map.png` or `save section.pdf` for a still image. For animations, use `save h264 wind.mp4`, `save h265 wind.mp4` or `save wind.gif` with FFmpeg. Enter `save png`, `save pdf` or `save gif` to open a form. `batch time #1 #8 png` saves separate images. `batch` also accepts level ranges, PDF and an output directory.
- **Choose defaults.** `save theme dark` or `save theme light` changes the export background. For future exports use `save default theme light` or `save default theme dark` and `save default destination local` or `save default destination remote`. `defaults` controls width, resolution, movie size and frame rate. Choose `codec h264`, `codec h265` or `codec gif`.
- **Recall settings.** `views` saves or reopens named plot settings. `prefs` includes `theme system`, `theme light`, `theme dark`, language and indexing.
- **Manage data.** `stats` recalculates statistics. `prepare` precomputes ranges for all levels. Set the cloud disk cache limit with `cache 512m`, `cache 1g`, `cache 2g`, `cache 5g`, `cache 10g` or `cache off`.

</details>

## Update or uninstall

Run `vl update` on your laptop and on each server. Use `vl update --dry-run` to preview the update.

Close Viloka on the machine you want to remove it from. To preview the files and settings affected, run `vl uninstall --dry-run`. To remove a copy installed by the Viloka installer, run the following command on that machine.

```sh
vl uninstall
```

**By default, this also deletes your Viloka settings, dataset registrations, command history, saved views and caches.** Use `vl uninstall --keep-data` to retain them for a future installation. Both commands remove the local SSH display setup and leave source datasets and exported files in place. A PATH entry shared with other tools is kept.

## License and credits

Viloka is distributed under the [MIT License](LICENSE). See [NOTICE.md](NOTICE.md) for third-party credits, including attribution for [ERA5 accessed through Google Cloud](NOTICE.md#era5-data-accessed-through-google-cloud).

Parts of Viloka were developed with assistance from OpenAI Codex.
