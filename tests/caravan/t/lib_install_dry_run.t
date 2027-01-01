# caravan: `caravan lib install --dry-run` prints the distributions an install would build, as
# a tree, with -v each one's requirements, and installs nothing. From cpanminus's
# --showdeps, --scandeps and --info tests: mymeta_yml.t, scandeps_dists.t, prereq_cycle.t,
# showdeps_configure_fails.t, features.t, installdeps_release_cpanfile.t, backpan_search.t,
# dev_release.t and mirror.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use JSON::PP ();

my $app = cli(clean => 1);
my $testdist = Path::Tiny->new("../cpanm/testdist")->absolute;
# a build writes into a directory target: each test gets its own copy
my $dist = sub {
    my $name = shift;
    system("cp", "-R", $testdist->child($name)->stringify, $app->dir->stringify) == 0 or die "cp $name";
    "./$name";
};
my $plan = sub { $app->run("lib", "install", "-L", "lib", "--dry-run", @_); $app->stdout };
my $log = sub { $app->build_log };

# nothing is installed, and the plan names each dist with its PAUSE path
my $out = $plan->("Try::Tiny");
is $app->exit_code, 0, "a dry run succeeds" or diag $app->stderr;
like $out, qr{^Try-Tiny-[\d.]+ \(ETHER/Try-Tiny-[\d.]+\.tar\.gz\)$}m, "a dist and its AUTHOR/FILE";
unlike $out, qr{E/ET/}, "not the full PAUSE path";
ok !$app->dir->child("lib")->exists, "nothing is installed";

# -v: the requirements a Module::Install dist's MYMETA.yml lists. MI-EUMM ships no inc/:
# its configure needs a perl with Module::Install, which the scratch perl has.
SKIP: {
    my $perl = Caravan::Test::scratch_perl()
      or skip "MI-EUMM needs a perl with Module::Install: no scratch perl ($Caravan::Test::SCRATCH_HINT)", 1;
    $out = $plan->("-v", "--perl", $perl, $dist->("MI-EUMM"));
    like $out, qr/^  - ExtUtils::MakeMaker\b/m, "MYMETA's requirement" or diag $app->stderr;
}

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
# version; caravan lib takes the newer line, as cpm does, and cpanm the older.)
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

# a directory to make a dist in, with a META.json (dynamic_config as given) and files
my $n = 0;
my $mkdist = sub {
    my(%a) = @_;
    my $d = $app->dir->child("made" . ++$n . "/$a{name}");
    $d->child("lib")->mkpath;
    $d->child("META.json")->spew(JSON::PP->new->canonical->encode({
        name => $a{name}, version => "1", dynamic_config => $a{dynamic} // 0,
        "meta-spec" => { version => 2 }, abstract => "x", author => ["x"], license => ["perl_5"], release_status => "stable",
        prereqs => { runtime => { requires => $a{requires} } },
    }));
    $d->child("Makefile.PL")->spew($a{makefile_pl} // qq{use ExtUtils::MakeMaker;\nWriteMakefile(NAME => "$a{name}", VERSION => "1");\n});
    $d;
};

# a required module that isn't anywhere, or a perl too new, fails the dry run as the
# install would
my $d = $mkdist->(name => "Caravan-Plan-Missing", requires => { "No::Such::Module::For::Caravan::Plan" => 0 });
$plan->("-v", "$d");
isnt $app->exit_code, 0, "a required module that can't be found fails the dry run";
like $app->stdout, qr/^  - No::Such::Module::For::Caravan::Plan \(runtime\)$/m, "the plan still lists it";
$d = $mkdist->(name => "Caravan-Plan-Perl", requires => { perl => "99.0" });
$plan->("$d");
isnt $app->exit_code, 0, "a perl the dist needs that this one isn't fails it too";

# the dry run configures a dynamic directory target in a copy: the checkout is left as it
# was, byte for byte
$d = $mkdist->(name => "Caravan-Plan-Inplace", dynamic => 1, requires => { "Try::Tiny" => 0 }, makefile_pl => <<'PL');
use ExtUtils::MakeMaker;
open my $fh, ">", "configured-here" or die; close $fh;
WriteMakefile(NAME => "Caravan-Plan-Inplace", VERSION => "1", PREREQ_PM => { "Try::Tiny" => 0 });
PL
$d->child("Makefile")->spew("# the user's own\n");
my $snapshot = sub { join "\n", map { my $f = $_; "$f " . (-f $f ? Path::Tiny->new($f)->slurp_raw : "dir") } sort map { "$_" } $d->children };
my $before = $snapshot->();
$out = $plan->("-v", "$d");
is $app->exit_code, 0 or diag $app->stderr;
like $out, qr/^  - Try::Tiny\b/m, "the requirements its Makefile.PL gives";
is $snapshot->(), $before, "the directory is byte-identical afterwards";

# a configure that fails: the plan is the original META's requirements, not a MYMETA the
# Makefile.PL left half written
$d = $mkdist->(name => "Caravan-Plan-Fails", dynamic => 1, requires => { "Try::Tiny" => 0 }, makefile_pl => <<'PL');
open my $fh, ">", "MYMETA.json" or die;
print $fh qq({"name":"Caravan-Plan-Fails","version":"1","meta-spec":{"version":2},"prereqs":{"runtime":{"requires":{"From::Partial::Mymeta":0}}}});
close $fh;
die "configure fails\n";
PL
$out = $plan->("-v", "$d");
isnt $app->exit_code, 0, "a target that fails to configure fails";
like $out, qr/^  - Try::Tiny \(runtime\)$/m, "its META's requirements";
unlike $out, qr/From::Partial::Mymeta/, "not the partial MYMETA's";

# the targets print in command-line order, though they're scanned in parallel
my @names = qw(Zed Mid Alpha Kay Bee Plain Other);
for my $n (@names) {
    my $d = $app->dir->child("order/$n");
    $d->child("lib")->mkpath;
    $d->child("lib/$n.pm")->spew("package $n;\nour \$VERSION = '0.01';\n1;\n");
    $d->child("Makefile.PL")->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => '$n', VERSION_FROM => 'lib/$n.pm');\n");
}
my $want = join "", map "$_-0.01\n", @names;
my @got = map { $plan->("-j", "4", map "./order/$_", @names) } 1..5;
is_deeply \@got, [($want) x 5], "the targets in the order they're named" or diag $app->stderr;

done_testing;
