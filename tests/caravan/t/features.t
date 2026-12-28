# caravan: cpanfile features, as uv treats extras. cpanfile.snapshot pins every feature's
# requirements; caravan install puts only the chosen ones on @INC: --feature NAME,
# --all-features. caravan update (add, remove...) keeps the last install's choice; a plain
# caravan install drops it. Carmel has no features: caravan install ignored them before.
use strict;
use Test::More;
use version;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $app = cli(clean => 1);
$app->write_cpanfile(<<'CF');
requires 'Try::Tiny';
feature 'tf', 'Test::Fatal' => sub {
    requires 'Test::Fatal';
};
CF
my $snap = sub { $app->dir->child('cpanfile.snapshot')->slurp };
my $has = sub {
    $app->run("exec", "perl", "-e", 'print eval { require Test::Fatal; 1 } ? "yes" : "no"');
    $app->stdout;
};

$app->run_ok("install");
like $snap->(), qr/^  Test-Fatal-/m, "the snapshot pins the feature";
is $has->(), "no", "but it isn't installed";

$app->run_ok("install", "--feature", "tf");
is $has->(), "yes", "--feature tf";

$app->run_ok("update");
is $has->(), "yes", "caravan update keeps it";

$app->run_ok("install");
is $has->(), "no", "a plain caravan install drops it";

$app->run_ok("install", "--all-features");
is $has->(), "yes", "--all-features";

$app->run("install", "--feature", "nope");
isnt $app->exit_code, 0, "an unknown feature";
like $app->stderr, qr/^error: the cpanfile has no feature .nope. \(its features: tf\)$/m, "in the main CLI's style" or diag $app->stderr;

# versions in and out of a feature (from cpm's 19_cpmfile.t and 32_feature.t): exact versions
# are kept, a feature's module is on @INC only with --feature, and a feature's range applies
# to the module wherever it's required, as the snapshot covers every feature
my $versions = sub {
    my $p = shift;
    $p->run_ok("exec", "perl", "-e", 'print join " ", map { eval "require $_; $_->VERSION" // "none" } @ARGV', @_);
    $p->stdout;
};
my $exact = cli();
$exact->write_cpanfile("requires 'File::pushd', '== 1.014';\nfeature 'hoge', 'x' => sub {\n    requires 'common::sense', '== 3.75';\n};\n");
$exact->run_ok("install");
is $versions->($exact, "File::pushd", "common::sense"), "1.014 none", "File::pushd 1.014; common::sense isn't on \@INC";
$exact->run_ok("install", "--feature", "hoge");
is $versions->($exact, "File::pushd", "common::sense"), "1.014 3.75", "--feature hoge: common::sense 3.75";

my $range = cli();
$range->write_cpanfile("requires 'File::pushd';\nfeature 'foo', 'x' => sub {\n    requires 'Data::Section::Simple';\n    requires 'File::pushd', '< 1.014';\n};\n");
$range->run_ok("install");
my ($pushd, $dss) = split ' ', $versions->($range, "File::pushd", "Data::Section::Simple");
isnt $pushd, "none", "File::pushd is on \@INC";
ok(version->parse($pushd) < version->parse("1.014"), "the feature's range for File::pushd, without --feature too ($pushd)");
is $dss, "none", "Data::Section::Simple isn't on \@INC";
$range->run_ok("install", "--feature", "foo");
($pushd, $dss) = split ' ', $versions->($range, "File::pushd", "Data::Section::Simple");
isnt $pushd, "none", "--feature foo: File::pushd is on \@INC";
ok(version->parse($pushd) < version->parse("1.014"), "--feature foo: File::pushd < 1.014 ($pushd)");
isnt $dss, "none", "and Data::Section::Simple";

# Carton installs every feature and takes `--without NAME` (from xt/cli/without.t): the main
# CLI pins every feature and puts one on @INC only when it's chosen, --frozen too
my $stream = cli();
$stream->write_cpanfile("requires 'Try::Tiny';\n\nfeature 'stream' => sub {\n  requires 'Stream::Buffered', '== 0.01';\n};\n");
my $sb = sub {
    $stream->run_ok("exec", "perl", "-e", 'print eval { require Stream::Buffered; Stream::Buffered->VERSION } // "none"');
    $stream->stdout;
};
$stream->run_ok("install");
like $stream->dir->child('cpanfile.snapshot')->slurp, qr/^  Stream-Buffered-0\.01$/m, "the snapshot pins the feature's Stream-Buffered-0.01";
is $sb->(), "none", "a plain install (Carton's --without stream) leaves it off \@INC";
$stream->run_ok("list");
like $stream->stdout, qr/^Stream::Buffered \(0\.01\)$/m, "caravan list shows the feature's Stream::Buffered 0.01";
$stream->run_ok("install", "--frozen", "--feature", "stream");
is $sb->(), "0.01", "install --frozen --feature stream: Stream::Buffered 0.01";
$stream->run_ok("install", "--frozen", "--all-features");
is $sb->(), "0.01", "--frozen --all-features too";
$stream->run_ok("install", "--frozen");
is $sb->(), "none", "and --frozen without it leaves it off again";

done_testing;
