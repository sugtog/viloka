# Viloka data and asset credits

## ERA5 data accessed through Google Cloud

`vl -g era5` reads hourly pressure-level fields from [ARCO-ERA5](https://github.com/google-research/arco-era5), a copy of ERA5 prepared by Google Research and hosted in Google Cloud Public Datasets. Viloka retrieves the requested data at run time. The distribution does not include the archive. Recent fields marked ERA5T are provisional and may change.

ECMWF produces ERA5 for the Copernicus Climate Change Service (C3S). The [Climate Data Store entry for ERA5 hourly data on pressure levels](https://doi.org/10.24381/cds.bd0915c6) lists the [Creative Commons Attribution 4.0 International license](https://creativecommons.org/licenses/by/4.0/) for the data. The [license text](licenses/ERA5-LICENSE.txt) is included here. Viloka's MIT license covers the software.

When sharing data or figures, credit ECMWF and C3S, identify Google Cloud ARCO-ERA5 as the source, link to the license and describe your changes, including any subsetting, averaging or filtering. For research, cite the ERA5 dataset and [Carver and Merose (2023), the ARCO-ERA5 dataset description](https://ams.confex.com/ams/103ANNUAL/meetingapp.cgi/Paper/415842). Neither the European Commission nor ECMWF is responsible for how these data or derived results are used.

## ERA5 demonstration

The recordings use daily means of [ERA5 pressure-level data](https://cds.climate.copernicus.eu/datasets/reanalysis-era5-pressure-levels?tab=overview) on a 0.5° grid. The maps show specific humidity, wind and humidity anomalies relative to 1991–2020. Viloka calculates zonal moisture advection (−u ∂q/∂x) from daily mean specific humidity and zonal wind, then integrates it over 1000–100 hPa with pressure weights (dp/g).

The Hovmöller diagram shows the 20–100 day component of 850 hPa zonal wind. Viloka applies a Lanczos bandpass filter to daily winds from 7 March 2017 through 25 December 2018, then averages over 5°S–5°N. The diagram covers 70°E–180°E in January and February 2018. The time series is taken at 160°E.

Contains modified Copernicus Climate Change Service information 1991–2020. Neither the European Commission nor ECMWF is responsible for any use that may be made of the Copernicus information or data it contains.

## Wordmark

The Viloka banner uses custom lettering based on [Plus Jakarta Sans Bold](https://github.com/tokotype/PlusJakartaSans) by Gumpita Rahayu, released under the [SIL Open Font License 1.1](https://github.com/google/fonts/blob/main/ofl/plusjakartasans/OFL.txt). Copyright 2020 The Plus Jakarta Sans Project Authors.

## Fonts

Viloka embeds five font files under the SIL Open Font License 1.1. Each family's `OFL.txt` includes its copyright notice and license.

- [Inter 4.001](https://github.com/rsms/inter) — Copyright 2016 The Inter Project Authors (font metadata). Copyright 2020 The Inter Project Authors (OFL notice). Viloka uses regular and italic instances at weight 400 and optical size 14, plus a subset of the tabular digits. The derived font names include “Viloka”.
- [Noto Sans JP 2.004-H2](https://github.com/google/fonts/tree/66a36c8c94b1a5d992ee4e7f392fccfe4945767c/ofl/notosansjp) — Copyright 2014–2021 Adobe, with Reserved Font Name “Source”. Viloka uses a fixed instance at weight 400.
- [JetBrains Mono 2.304](https://github.com/JetBrains/JetBrainsMono/tree/v2.304) — Copyright 2020 The JetBrains Mono Project Authors. Viloka embeds the original Regular font.

## Colormaps

Viloka sampled each continuous colormap at 256 equally spaced positions, discarded the alpha channel, and rounded the RGB values to 8 bits per channel. The discrete precipitation scale retains its nine colors.

- kochi 0.1.0 (`b20460d`) — `cmthermal`, `vapor`, `diversus_v3`, `diversus_v4`, and `jma_precip`.
- [cmocean 4.0.3](https://matplotlib.org/cmocean/) — Copyright (c) 2015 Kristen M. Thyng. See `LICENSE-cmocean` and [Thyng et al. (2016)](https://doi.org/10.5670/oceanog.2016.66).
- [Matplotlib 3.11.2](https://matplotlib.org/stable/users/explain/colors/colormaps.html) — Copyright (c) 2012- Matplotlib Development Team; All Rights Reserved. See `LICENSE-matplotlib`.
- [ColorBrewer](https://colorbrewer2.org/) — Copyright (c) 2002 Cynthia Brewer, Mark Harrower, and The Pennsylvania State University. Viloka uses the Matplotlib versions of `YlGnBu`, `RdBu` (reversed), `BrBG`, `PiYG`, and `Blues`. See `LICENSE-ColorBrewer` and `LICENSE-Apache-2.0`.

## Coastlines

Made with [Natural Earth](https://www.naturalearthdata.com/about/terms-of-use/). Viloka uses the public-domain coastline datasets at scales of 1:10 million, 1:50 million, and 1:110 million. Coordinates are rounded to the nearest millionth of a degree, consecutive duplicate points are removed, and the resulting lines are compressed for storage.
