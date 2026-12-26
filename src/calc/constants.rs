//! kochi の物理定数を SI 単位で保持する。
use super::Constant;

const fn c(
    name: &'static str,
    value: f64,
    unit: &'static str,
    aliases: &'static [&'static str],
) -> Constant {
    Constant {
        name,
        value,
        unit,
        aliases,
    }
}

pub(crate) const ALL: &[Constant] = &[
    c(
        "MOLAR_GAS_CONSTANT",
        8.31446261815324,
        "J K^-1 mol^-1",
        &["R_u"],
    ),
    c("BOLTZMANN_CONSTANT", 1.380649e-23, "J K^-1", &["k_B"]),
    c("AVOGADRO_CONSTANT", 6.02214076e23, "mol^-1", &["N_A"]),
    c(
        "STEFAN_BOLTZMANN_CONSTANT",
        5.670374419e-8,
        "W m^-2 K^-4",
        &["sigma_SB", "σ_SB"],
    ),
    c("PLANCK_CONSTANT", 6.62607015e-34, "J s", &[]),
    c("SPEED_OF_LIGHT", 299792458.0, "m s^-1", &["c_0"]),
    c(
        "GRAVITATIONAL_CONSTANT",
        6.67430e-11,
        "m^3 kg^-1 s^-2",
        &["G"],
    ),
    c("CELSIUS_OFFSET", 273.15, "K", &[]),
    c("EARTH_RADIUS", 6.371e6, "m", &[]),
    c("EARTH_EQUATORIAL_RADIUS", 6.3781e6, "m", &[]),
    c("EARTH_POLAR_RADIUS", 6.3568e6, "m", &[]),
    c(
        "EARTH_ANGULAR_VELOCITY",
        7.2921150e-5,
        "rad s^-1",
        &["Omega_E", "Ω_E"],
    ),
    c("EARTH_MASS", 5.9722e24, "kg", &[]),
    c("OCEAN_MASS", 1.4e21, "kg", &[]),
    c("ATMOSPHERE_MASS", 5.1480e18, "kg", &[]),
    c("STANDARD_GRAVITY", 9.80665, "m s^-2", &["g"]),
    c("STANDARD_SEA_LEVEL_PRESSURE", 101325.0, "Pa", &[]),
    c("STANDARD_SEA_LEVEL_TEMPERATURE", 288.15, "K", &[]),
    c("STANDARD_SEA_LEVEL_AIR_DENSITY", 1.225, "kg m^-3", &[]),
    c("ASTRONOMICAL_UNIT", 149597870700.0, "m", &[]),
    c("SOLAR_RADIUS", 6.957e8, "m", &[]),
    c("SOLAR_MASS", 1.9884e30, "kg", &[]),
    c("SOLAR_LUMINOSITY", 3.828e26, "W", &[]),
    c("TOTAL_SOLAR_IRRADIANCE", 1361.0, "W m^-2", &[]),
    c(
        "SOLAR_GRAVITATIONAL_PARAMETER",
        1.3271244e20,
        "m^3 s^-2",
        &[],
    ),
    c("MOLAR_MASS_DRY_AIR", 0.028964917, "kg mol^-1", &["M_d"]),
    c(
        "GAS_CONSTANT_DRY_AIR",
        287.052874,
        "J kg^-1 K^-1",
        &["R_d", "Rd"],
    ),
    c("CP_DRY_AIR", 1004.0, "J kg^-1 K^-1", &["c_p", "cp", "c_pd"]),
    c("CV_DRY_AIR", 717.0, "J kg^-1 K^-1", &["c_v", "cv", "c_vd"]),
    c("KAPPA_DRY_AIR", 0.2859, "1", &["kappa", "κ"]),
    c("GAMMA_DRY_AIR", 1.4, "1", &["gamma", "γ"]),
    c("DENSITY_DRY_AIR_0C_1ATM", 1.2923, "kg m^-3", &[]),
    c("MOLAR_MASS_WATER", 0.01801528, "kg mol^-1", &["M_v"]),
    c(
        "GAS_CONSTANT_WATER_VAPOR",
        461.523,
        "J kg^-1 K^-1",
        &["R_v", "Rv"],
    ),
    c("EPSILON", 0.622, "1", &["epsilon", "ε"]),
    c("DENSITY_LIQUID_WATER_0C", 999.84, "kg m^-3", &[]),
    c("DENSITY_ICE_0C", 916.7, "kg m^-3", &[]),
    c("CP_LIQUID_WATER_0C", 4218.0, "J kg^-1 K^-1", &[]),
    c("CP_ICE_0C", 2106.0, "J kg^-1 K^-1", &[]),
    c(
        "LATENT_HEAT_VAPORIZATION_0C",
        2.5008e6,
        "J kg^-1",
        &["L_v", "Lv"],
    ),
    c("LATENT_HEAT_VAPORIZATION_20C", 2.4535e6, "J kg^-1", &[]),
    c("LATENT_HEAT_VAPORIZATION_100C", 2.2564e6, "J kg^-1", &[]),
    c("LATENT_HEAT_FUSION_0C", 3.3355e5, "J kg^-1", &["L_f", "Lf"]),
    c(
        "LATENT_HEAT_SUBLIMATION_0C",
        2.8341e6,
        "J kg^-1",
        &["L_s", "Ls"],
    ),
    c("CP_WATER_VAPOR", 1846.092, "J kg^-1 K^-1", &["c_pv"]),
    c("CV_WATER_VAPOR", 1384.569, "J kg^-1 K^-1", &["c_vv"]),
    c("pi", std::f64::consts::PI, "1", &["π"]),
    c("e", std::f64::consts::E, "1", &[]),
];

pub(crate) fn get(key: &str) -> Option<&'static Constant> {
    ALL.iter()
        .find(|c| c.name == key || c.aliases.contains(&key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn names_and_aliases_are_unique() {
        let mut names = HashSet::new();
        for c in ALL {
            for key in std::iter::once(&c.name).chain(c.aliases) {
                assert!(names.insert(*key), "duplicate constant: {key}");
                assert_eq!(get(key).unwrap().name, c.name);
            }
        }
        assert_eq!(get("L_v").unwrap().value, 2.5008e6);
        assert!(get("l_v").is_none());
    }
}
