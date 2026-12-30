# caravan: a script's own environment is built for the perl that runs the script, as the
# caller's directory picks it. With plenv, the shim reads .plenv-version from the cwd, and
# the environment's own directory (under $CARAVAN_HOME) would get plenv's global perl instead:
# the environment was built for that one, then found out of date on every run.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;
use Capture::Tiny qw(capture);
use File::pushd ();
use JSON::PP ();
use Path::Tiny ();
use Cwd ();

my $caravan = Caravan::Test::caravan_bin();
delete @ENV{qw(CARAVAN_PERL PLENV_VERSION PLENV_DIR)};

# a stand-in for public CPAN (Caravan::Test::Web), so the latest Try::Tiny stays 0.32 when CPAN
# has a newer one
my $web = Caravan::Test::Web->new;
$web->release('Try-Tiny', $_) for '0.30', '0.31', '0.32';
$web->release('Class-Tiny', '1.008');
$web->public_index;
local $ENV{CARAVAN_TEST_WEB} = $web->dir;

my $scratch = Caravan::Test::scratch_perl() or plan skip_all => "needs a scratch perl (tests/.scratch-perl)";
my $main = Cwd::abs_path($^X);
my ($v1, $v2) = map { my $v = `$_ -e 'print \$]'`; $v } $main, $scratch;
plan skip_all => "the scratch perl is this perl's version ($v1)" if $v1 eq $v2;

my $app = cli(clean => 1);

# a plenv root: a shim that picks the perl as plenv does (the nearest .plenv-version, else
# the global version file), and two versions: "main" global, "scratch" in the caller's dir
my $root = Path::Tiny->tempdir;
$root->child("versions")->mkpath;
symlink Path::Tiny::path($main)->parent->parent, $root->child("versions/main") or die $!;
symlink Path::Tiny::path($scratch)->parent->parent, $root->child("versions/scratch") or die $!;
$root->child("version")->spew("main\n");
$root->child("shims")->mkpath;
$root->child("shims/perl")->spew(<<'SH');
#!/bin/sh
d=$PWD v=
while :; do
  for f in .perl-version .plenv-version; do
    if [ -z "$v" ] && [ -f "$d/$f" ]; then v=$(head -n1 "$d/$f"); fi
  done
  [ -n "$v" ] || [ "$d" = / ] && break
  d=$(dirname "$d")
done
[ -n "$v" ] || v=$(head -n1 "$PLENV_ROOT/version")
exec "$PLENV_ROOT/versions/$v/bin/perl" "$@"
SH
chmod 0755, $root->child("shims/perl");

# the caller's directory, outside $CARAVAN_HOME's ancestors
my $work = Path::Tiny->tempdir;
$work->child(".plenv-version")->spew("scratch\n");

my $run = sub {
    my %env = $app->_env;
    local @ENV{keys %env} = values %env;
    local $ENV{PLENV_ROOT} = "$root";
    local $ENV{PATH} = "$root/shims:$ENV{PATH}";
    my @cmd = @_;
    my $pushd = File::pushd::pushd "$work";
    my ($out, $err, $code) = capture { system @cmd; $? >> 8 };
    return ($out, $err, $code);
};

my $probe = 'print eval { require Try::Tiny; 1 } ? "Try::Tiny $Try::Tiny::VERSION\n" : "no Try::Tiny\n"; print "perl $]\n";';
my ($out, $err, $code) = $run->($caravan, "run", "--with", "Try::Tiny", "-e", $probe);
is $code, 0 or diag $err;
is $out, "Try::Tiny 0.32\nperl $v2\n", "the script runs with the caller's perl, its module too";
unlike $err, qr/out of date/, "a new environment isn't out of date";
unlike $err, qr/^!/m, "no warning about another perl" or diag $err;
my @installs = $err =~ /^Installed \d+ dist/mg;
is scalar @installs, 1, "one install" or diag $err;

($out, $err, $code) = $run->($caravan, "run", "--with", "Try::Tiny", "-e", $probe);
is $code, 0 or diag $err;
is $out, "Try::Tiny 0.32\nperl $v2\n";
is $err, "", "the second run finds it installed: not out of date, nothing installed";

my $scripts = $app->dir->child(".state/caravan-home/scripts");
my @envs = map { JSON::PP::decode_json($_->child(".caravan/env.json")->slurp_raw) } grep { $_->child(".caravan/env.json")->exists } $scripts->children;
is scalar @envs, 1, "one environment";
is $envs[0]{perl}{version}, `$scratch -MConfig -e 'print \$Config{version}'`, "built for the caller's perl"
  or diag explain $envs[0]{perl};
is $envs[0]{perl}{path}, Cwd::abs_path($scratch), "the perl the caller's plenv picks";

done_testing;
