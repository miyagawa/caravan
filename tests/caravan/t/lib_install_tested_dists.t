# caravan: with -t and parallel builds, a dist whose tests fail isn't installed and the others
# are; build.log starts with caravan's own line, and the build logs have each dist's fetch,
# test step and test output; a later run tests only the dists it builds.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;
use IO::Compress::Gzip qw(gzip $GzipError);

# own_home: its builds and build logs are this test's
my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");

# an index with a dist needing two others, whose tests print as they go, and a dist
# whose tests fail
my $pan = $app->dir->child("pan");
my $authors = $pan->child("authors/id/C/CA/CARAVANTEST");
$authors->mkpath;
$pan->child("modules")->mkpath;
my @index;
sub dist {
    my ($name, $requires, $test) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $file = $name) =~ s/^Caravan-//;
    my $dir = $app->dir->child("src/$name-1.0");
    $app->path("src/$name-1.0/lib/Caravan/$file.pm")->spew("package $module;\nour \$VERSION = '1.0';\n1;\n");
    my $req = join ", ", map { "'$_' => 0" } @$requires;
    $dir->child("Makefile.PL")->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '1.0', PREREQ_PM => { $req });\n");
    $app->path("src/$name-1.0/t/basic.t")->spew($test);
    system("tar", "czf", $authors->child("$name-1.0.tar.gz")->stringify, "-C", $app->dir->child("src")->stringify, "$name-1.0") == 0 or die;
    push @index, sprintf("%-40s %s  %s\n", $module, "1.0", "C/CA/CARAVANTEST/$name-1.0.tar.gz");
}
# a few lines a while apart, so two dists' tests running at once overlap
my $slow = sub {
    my $tag = shift;
    qq{use Test::More; \$| = 1; for my \$i (1..6) { select undef, undef, undef, 0.15; diag "$tag line \$i"; ok 1 } done_testing;\n};
};
dist("Caravan-RepB", [], $slow->("rep-b"));
dist("Caravan-RepC", [], $slow->("rep-c"));
dist("Caravan-RepA", ["Caravan::RepB", "Caravan::RepC"], $slow->("rep-a"));
dist("Caravan-RepFail", [], qq{use Test::More; \$| = 1; for my \$i (1..6) { select undef, undef, undef, 0.15; diag "rep-fail line \$i"; ok 1 } ok 0, "fails"; done_testing;\n});
my $text = "File: 02packages.details.txt\nLine-Count: " . @index . "\n\n" . join "", sort @index;
gzip \$text => $pan->child("modules/02packages.details.txt.gz")->stringify or die $GzipError;

my @install = ("lib", "install", "-t", "-j4", "--default-index", "file://$pan", "-L", "lib");
$app->run_fails(@install, "Caravan::RepA", "Caravan::RepFail");
like $app->stderr, qr/Caravan::RepFail's tests failed/;
for my $d (qw(Caravan-RepA Caravan-RepB Caravan-RepC)) {
    is installed($lib)->{"$d-1.0"}{pathname}, "C/CA/CARAVANTEST/$d-1.0.tar.gz", "$d installed";
}
ok !installed_version($lib, "Caravan-RepFail"), "Caravan-RepFail isn't";

my $log = $app->build_log;
my ($header) = split /\n/, $app->run_dir->child("build.log")->slurp;
like $header, qr/^caravan \(caravan\) \d+\.\d+\.\d+\S* on perl 5\.\d+ built for \S+$/, "caravan's own first line";
my @dists = qw(Caravan-RepA-1.0 Caravan-RepB-1.0 Caravan-RepC-1.0 Caravan-RepFail-1.0);
for my $d (@dists) {
    like $log, qr/^Fetching file:\S+\/C\/CA\/CARAVANTEST\/\Q$d\E\.tar\.gz$/m, "${d}'s url";
    like $log, qr/^Building and testing \Q$d\E$/m, "$d tested";
    (my $tag = $d) =~ s/^Caravan-Rep(\w+)-1\.0$/rep-\L$1/;
    like $log, qr/^# \Q$tag\E line 6$/m, "with its test output";
}
like $log, qr/^Built Caravan-RepB-1\.0$(?:.*\n)*^Building and testing Caravan-RepA-1\.0$/m, "the dependencies built first";
like $log, qr/^Built Caravan-RepC-1\.0$(?:.*\n)*^Building and testing Caravan-RepA-1\.0$/m;

# nothing to build: nothing tested
$app->run_ok(@install, "Caravan::RepA");
unlike $app->build_log, qr/^Building and testing/m, "up to date: no dist tested";
is installed_version($lib, "Caravan-RepA"), "1.0";

# reinstalled: that dist alone is tested again
$app->run_ok(@install, "--reinstall", "Caravan::RepB");
$log = $app->build_log;
like $log, qr/^Building and testing Caravan-RepB-1\.0$/m, "the reinstalled dist is tested";
like $log, qr/^# rep-b line 6$/m;
unlike $log, qr/^Building and testing Caravan-Rep(?!B-)/m, "and no other";
is installed_version($lib, "Caravan-RepB"), "1.0";

done_testing;
