# bead: install --frozen takes every module from cpanfile.snapshot and writes neither the
# snapshot nor its sha256 lock. A new requirement is refused even when another project
# already built it into the artifact repository. A snapshot written by Carton (or cpm)
# gives the versions for a plain install too, older ones included.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::LibDir;


my $other = cli();
$other->write_cpanfile("requires 'Hash::MultiValue';\n");
$other->run_ok("install");    # Hash::MultiValue is in the shared artifact repository now

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->run_ok("install");
my $snap = $app->dir->child('cpanfile.snapshot')->slurp_raw;
my $lock = $app->dir->child('cpanfile.snapshot.sha256')->slurp_raw;

$app->run_ok("install", "--frozen");
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "snapshot untouched";
is $app->dir->child('cpanfile.snapshot.sha256')->slurp_raw, $lock, "lock untouched";

$app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Hash::MultiValue';\n");
$app->run_fails("install", "--frozen");
like $app->stderr, qr/Hash::MultiValue \(required by the cpanfile\) isn't in cpanfile\.snapshot/;
is $app->dir->child('cpanfile.snapshot')->slurp_raw, $snap, "still untouched";

# a Carton snapshot, not bead's: its versions are installed, JSON 2.90 too (CPAN has newer);
# then everything is up to date. From cpm's 15_snapshot.t.
my $carton = cli();
$carton->write_cpanfile("requires 'Distribution::Metadata', '== 0.04';\n");
my $carton_snap = <<'___';
# carton snapshot format: version 1.0
DISTRIBUTIONS
  CPAN-DistnameInfo-0.12
    pathname: G/GB/GBARR/CPAN-DistnameInfo-0.12.tar.gz
    provides:
      CPAN::DistnameInfo 0.12
    requirements:
      ExtUtils::MakeMaker 0
      Test::More 0
  Distribution-Metadata-0.04
    pathname: S/SK/SKAJI/Distribution-Metadata-0.04.tar.gz
    provides:
      Distribution::Metadata 0.04
      Distribution::Metadata::Factory undef
    requirements:
      CPAN::DistnameInfo 0
      CPAN::Meta 0
      ExtUtils::MakeMaker 0
      ExtUtils::Packlist 0
      JSON 0
      Module::Metadata 0
      perl 5.008001
  JSON-2.90
    pathname: M/MA/MAKAMAKA/JSON-2.90.tar.gz
    provides:
      JSON 2.90
      JSON::Backend::PP 2.90
      JSON::Boolean 2.90
    requirements:
      ExtUtils::MakeMaker 0
      Test::More 0
___
$carton->write_file("cpanfile.snapshot", $carton_snap);
$carton->run_ok("install", "--local");
my $local = $carton->dir->child("local");
is installed_version($local, "Distribution-Metadata"), "0.04", "the snapshot's Distribution-Metadata";
is installed_version($local, "JSON"), "2.90", "and its JSON, older than CPAN's";
is installed_version($local, "CPAN-DistnameInfo"), "0.12";
$carton->run_ok("install", "--local");
like $carton->stderr, qr/^Up to date \(3 dists\)$/m, "a second install: nothing to install" or diag $carton->stderr;
is_deeply [ $carton->dir->child("cpanfile.snapshot")->slurp =~ /^  (\S+)$/mg ],
    [qw(CPAN-DistnameInfo-0.12 Distribution-Metadata-0.04 JSON-2.90)], "the snapshot keeps its versions";

done_testing;
