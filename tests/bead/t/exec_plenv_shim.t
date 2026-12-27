# bead: with plenv's shim as `perl` on PATH, bead run and bead exec run the perl the shim
# would pick, without the shim (a shell script that runs `plenv exec`, ~40ms a run), and put
# that perl's bin directory in the command's PATH ahead of the shim, as `plenv exec` does.
# When plenv's choice doesn't resolve, or BEAD_DISABLE=plenv-shim, the shim runs as before.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Path::Tiny ();
use Cwd ();

my $bead = Bead::Test::bead_bin();
delete @ENV{qw(BEAD_PERL BEAD_DISABLE PLENV_VERSION PLENV_DIR)};

my $scratch = Bead::Test::scratch_perl() or plan skip_all => "needs a scratch perl (tests/.scratch-perl)";
$scratch = Cwd::abs_path($scratch);
my $prefix = Path::Tiny::path($scratch)->parent->parent;

# a plenv root: versions "a" and "b" (the scratch perl), "a" global, and a shim that says it ran
my $root = Path::Tiny->tempdir;
$root->child("versions")->mkpath;
symlink $prefix, $root->child("versions/$_") or die $! for qw(a b);
$root->child("version")->spew("a\n");
$root->child("shims")->mkpath;
my $log = $root->child("shim.log");
$root->child("shims/perl")->spew(<<"SH");
#!/bin/sh
echo perl >> '$log'
exec '$scratch' "\$@"
SH
chmod 0755, $root->child("shims/perl");

my $app = cli(clean => 1);
$app->write_cpanfile("");
$app->write_file("show_path.pl", 'print "$ENV{PATH}\n";');

my $shim_ran = sub { my $ran = -e $log && $log->slurp =~ /perl/; $log->remove; $ran };
my $first_path = sub { (split /:/, $app->stdout)[0] =~ s/\n\z//r };
my %plenv = (PLENV_ROOT => "$root", PATH => "$root/shims:$ENV{PATH}");
my $with = sub {
    my ($env, @cmd) = @_;
    local @ENV{keys %plenv, keys %$env} = (values %plenv, values %$env);
    $app->cmd(@cmd);
    is $app->exit_code, 0, "@cmd" or diag $app->stderr;
};

$with->({}, $bead, "install");
$shim_ran->();

for my $cmd (["exec", "perl", "-e", 'print "$ENV{PATH}\n"'], ["exec", "--", "perl", "show_path.pl"], ["run", "-e", 'print "$ENV{PATH}\n"'], ["run", "show_path.pl"]) {
    $with->({}, $bead, @$cmd);
    ok !$shim_ran->(), "bead @$cmd doesn't run the shim";
    is $first_path->(), "$root/versions/a/bin", "the command's PATH has plenv's perl first";
}

# a script's own environment
$app->write_file("own.pl", 'print "$ENV{PATH}\n";');
$with->({}, $bead, "run", "--script", "own.pl");
ok !$shim_ran->(), "bead run --script doesn't run the shim";
is $first_path->(), "$root/versions/a/bin", "nor does the script's own environment";

# a perl the command runs itself finds plenv's, not the shim
$with->({}, $bead, "exec", "--", "sh", "-c", 'perl -e 1; echo "$PATH"');
ok !$shim_ran->(), "a perl started by the command doesn't run the shim either";
is $first_path->(), "$root/versions/a/bin", "a non-perl command gets the same PATH";

# plenv's rules pick the version
$with->({ PLENV_VERSION => "b" }, $bead, "exec", "perl", "show_path.pl");
ok !$shim_ran->(), "PLENV_VERSION";
is $first_path->(), "$root/versions/b/bin", "PLENV_VERSION picks the version";

$app->write_file(".plenv-version", "b\n");
$with->({}, $bead, "run", "show_path.pl");
ok !$shim_ran->(), ".plenv-version";
is $first_path->(), "$root/versions/b/bin", ".plenv-version picks the version";
$app->dir->child(".plenv-version")->remove;

$app->write_file(".perl-version", "b\n");
$with->({}, $bead, "run", "show_path.pl");
ok !$shim_ran->(), ".perl-version";
is $first_path->(), "$root/versions/b/bin", ".perl-version picks the version";
$app->dir->child(".perl-version")->remove;

# plenv lacks the version: the shim runs, and says what it says
$with->({ PLENV_VERSION => "nope" }, $bead, "exec", "perl", "show_path.pl");
ok $shim_ran->(), "a version plenv lacks runs the shim";
unlike $app->stdout, qr{\Q$root\E/versions/}, "and PATH doesn't change";

# the opt-out
for my $off ("plenv-shim", "all") {
    $with->({ BEAD_DISABLE => $off }, $bead, "exec", "perl", "show_path.pl");
    ok $shim_ran->(), "BEAD_DISABLE=$off runs the shim";
    unlike $app->stdout, qr{\Q$root\E/versions/}, "and PATH doesn't change";
}
$app->write_file("bead.toml", "[install]\ndisable = [\"plenv-shim\"]\n");
$with->({}, $bead, "run", "show_path.pl");
ok $shim_ran->(), "bead.toml's install.disable runs the shim";
$app->dir->child("bead.toml")->remove;

done_testing;
