# bead: `bead lib install --dry-run` prints the distributions an install would build, as
# a tree, with -v each one's requirements, and installs nothing. From cpanminus's
# --showdeps, --scandeps and --info tests: mymeta_yml.t, scandeps_dists.t, prereq_cycle.t,
# showdeps_configure_fails.t, features.t, installdeps_release_cpanfile.t, backpan_search.t,
# dev_release.t and mirror.t.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';

my $app = cli(clean => 1);
my $testdist = Path::Tiny->new("../cpanm/testdist")->absolute;
# a build writes into a directory target: each test gets its own copy
my $dist = sub {
    my $name = shift;
    system("cp", "-R", $testdist->child($name)->stringify, $app->dir->stringify) == 0 or die "cp $name";
    "./$name";
};
my $plan = sub { $app->run("lib", "install", "-L", "lib", "--dry-run", @_); $app->stdout };
my $log = sub { $app->dir->child(".state/bead-home/build.log")->slurp };

# nothing is installed, and the plan names each dist with its PAUSE path
my $out = $plan->("Try::Tiny");
is $app->exit_code, 0, "a dry run succeeds" or diag $app->stderr;
like $out, qr{^Try-Tiny-[\d.]+ \(ETHER/Try-Tiny-[\d.]+\.tar\.gz\)$}m, "a dist and its AUTHOR/FILE";
unlike $out, qr{E/ET/}, "not the full PAUSE path";
ok !$app->dir->child("lib")->exists, "nothing is installed";

# -v: the requirements a Module::Install dist's MYMETA.yml lists
$out = $plan->("-v", $dist->("MI-EUMM"));
like $out, qr/^  - ExtUtils::MakeMaker\b/m, "MYMETA's requirement";

# a dist that lists its own packages as requirements: they're left out
$out = $plan->("-v", $dist->("SelfDep"));
is $app->exit_code, 0;
unlike $out, qr/^\s*- SelfDep/m, "not its own modules";

# a target that fails to configure fails the run; one that configures doesn't
$plan->("-v", $dist->("ConfigureFails"));
isnt $app->exit_code, 0, "a failed configure fails the dry run";
like $app->stderr, qr/Configuring .* failed/;
$out = $plan->("-v", $dist->("HelloWorld-0.01"));
is $app->exit_code, 0, "one that configures doesn't" or diag $app->stderr;
like $out, qr/^  - ExtUtils::MakeMaker\b/m;

# optional features
my $sr = $dist->("Spreadsheet-Read-0.48");
$out = $plan->("-v", $sr);
like $out, qr/Test::NoWarnings/, "a requirement";
unlike $out, qr/CSV_XS/, "not an optional feature's";
$out = $plan->("-v", "--feature", "opt_csv", $sr);
like $out, qr/CSV_XS/, "--feature adds its requirements";
$out = $plan->("-v", "--all-features", $sr);
like $out, qr/CSV_XS/, "--all-features: each feature's";
like $out, qr/XLSX/;

# a release's shipped cpanfile isn't what it requires: its Makefile.PL is (cpanminus
# #300). A directory's cpanfile is the project's, and is.
my $tmp = Path::Tiny->tempdir;
system("tar", "-czf", "$tmp/Ships-Cpanfile-0.01.tar.gz", "-C", $testdist->stringify, "Ships-Cpanfile-0.01") == 0 or die "tar failed";
$out = $plan->("-v", "$tmp/Ships-Cpanfile-0.01.tar.gz");
like $out, qr/^  - Hash::MultiValue \(runtime\)$/m, "a tarball: its Makefile.PL's requirements";
unlike $out, qr/Acme::FromCpanfileOnly/, "not its cpanfile's";
$out = $plan->("-v", $dist->("Ships-Cpanfile-0.01"));
like $out, qr/^  - Acme::FromCpanfileOnly \(runtime\)$/m, "a directory: its cpanfile";

# a range: the newest release in it, from cpanmetadb's history. (cpanminus's test asks
# for Moose::Util::TypeConstraints<=2.0402, which two dists in the history have at that
# version; bead lib takes the newer line, as cpm does, and cpanm the older.)
$out = $plan->('Try::Tiny>=0.20,<0.30');
like $out, qr/^Try-Tiny-0\.29 /m, "the newest release the range allows";

# --dev: developer releases sorted by date, and no BackPAN lookups. Test::More is core,
# so --reinstall puts it in the plan.
$out = $plan->("--dev", "--reinstall", "Test::More");
is $app->exit_code, 0 or diag $app->stderr;
like $out, qr/^Test-Simple-/m, "Test::More's dist";
unlike $out, qr/Test-Simple-1\.005000_001/, "1.005 sorts by date";
unlike $log->(), qr/backpan/, "--dev doesn't search BackPAN";

# the index it's given is where the dists come from
$plan->("--default-index", "http://cpan.cpantesters.org", "Try::Tiny");
like $log->(), qr/cpan\.cpantesters\.org/, "--default-index's mirror";

done_testing;
