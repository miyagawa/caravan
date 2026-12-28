# caravan: a CPAN release named by its PAUSE path, `dist:AUTHOR/FILE` or the full
# `dist:A/AU/AUTHOR/FILE`, installs that release. From cpanminus's xt/author_dir.t and
# xt/dist_args.t, and the first step of xt/skip_satisfied.t (its --skip-satisfied steps are
# dropped: caravan has no --skip-satisfied).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $n = 0;
for my $case (
    ["JV/Getopt-Long-2.39.tar.gz",           "Getopt-Long", "2.39", "J/JV/JV/Getopt-Long-2.39.tar.gz", "Getopt::Long"],
    ["J/JV/JV/Getopt-Long-2.39.tar.gz",      "Getopt-Long", "2.39", "J/JV/JV/Getopt-Long-2.39.tar.gz", "Getopt::Long"],
    ["DOY/Try-Tiny-0.12.tar.gz",             "Try-Tiny",    "0.12", "D/DO/DOY/Try-Tiny-0.12.tar.gz",   "Try::Tiny"],
    ["D/DO/DOY/Try-Tiny-0.12.tar.gz",        "Try-Tiny",    "0.12", "D/DO/DOY/Try-Tiny-0.12.tar.gz",   "Try::Tiny"],
    ["J/JV/JV/Getopt-Long-2.47.tar.gz",      "Getopt-Long", "2.47", "J/JV/JV/Getopt-Long-2.47.tar.gz", "Getopt::Long"],
    ["JV/Getopt-Long-2.47.tar.gz",           "Getopt-Long", "2.47", "J/JV/JV/Getopt-Long-2.47.tar.gz", "Getopt::Long"],
    ["MIYAGAWA/Hash-MultiValue-0.13.tar.gz", "Hash-MultiValue", "0.13", "M/MI/MIYAGAWA/Hash-MultiValue-0.13.tar.gz", "Hash::MultiValue"],
    ["M/MI/MIYAGAWA/Hash-MultiValue-0.13.tar.gz", "Hash-MultiValue", "0.13", "M/MI/MIYAGAWA/Hash-MultiValue-0.13.tar.gz", "Hash::MultiValue"],
    ["MIYAGAWA/Hash-MultiValue-0.03.tar.gz", "Hash-MultiValue", "0.03", "M/MI/MIYAGAWA/Hash-MultiValue-0.03.tar.gz", "Hash::MultiValue"],
) {
    my($path, $dist, $version, $pathname, $module) = @$case;
    my $dir = "lib" . ++$n;
    my $lib = $app->dir->child($dir);
    $app->run_ok("lib", "install", "-L", $dir, "dist:$path");
    is installed_version($lib, $dist), $version, "dist:$path: $dist $version";
    is installed($lib)->{"$dist-$version"}{pathname}, $pathname, "dist:$path: fetched from $pathname";
    ok module_file($lib, $module), "dist:$path: $module in the lib";
}

done_testing;
