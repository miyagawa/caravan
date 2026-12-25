# bead: file: urls in a cpanfile are read from the directory of the cpanfile's real path, and
# %-decoded as URI::file decodes them (PER-178)
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli();
my $dir = $app->dir;

sub dist {
    my ($name, $module, $version) = @_;
    my $root = $dir->child("build/$name-$version");
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    $root->child($path)->parent->mkpath;
    $root->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$module", VERSION_FROM => "$path");\n});
    $root->child($path)->spew(qq{package $module;\nour \$VERSION = "$version";\n1;\n});
    $root->child('META.json')->spew(qq({"name":"$name","version":"$version","meta-spec":{"version":2},"provides":{"$module":{"file":"$path","version":"$version"}}}\n));
    my $dists = $dir->child('common/patches/my dists');
    $dists->mkpath;
    system("tar", "-C", $dir->child('build'), "-czf", $dists->child("$name-$version.tar.gz"), "$name-$version") == 0 or die;
}
dist('Bead-Test-Fu', 'Bead::Test::Fu', '1');
dist('Bead-Test-Ba', 'Bead::Test::Ba', '1');

# app/cpanfile is a link to common/cpanfile: file:patches/... is common/patches/...
$dir->child('common/cpanfile')->spew("requires 'Bead::Test::Fu', url => 'file:patches/my%20dists/Bead-Test-Fu-1.tar.gz';\n");
$dir->child('app')->mkpath;
symlink "../common/cpanfile", $dir->child('app/cpanfile') or die $!;

$app->cmd_in_dir('app', $bead, 'install');
is $app->exit_code, 0, "installs from the url next to the real cpanfile, %20 decoded" or diag $app->stderr;
$app->cmd_in_dir('app', $bead, "exec", "perl", "-MBead::Test::Fu", "-e", 'print $Bead::Test::Fu::VERSION');
is $app->stdout, "1";

# bead add writes the url relative to the real cpanfile, %-encoded
$app->cmd_in_dir('app', $bead, 'add', "../common/patches/my dists/Bead-Test-Ba-1.tar.gz");
is $app->exit_code, 0, "bead add a path with a space" or diag $app->stderr;
ok -l $dir->child('app/cpanfile'), "the cpanfile is still a link";
like $dir->child('common/cpanfile')->slurp, qr{^requires 'Bead::Test::Ba', url => 'file:patches/my%20dists/Bead-Test-Ba-1\.tar\.gz';$}m;
$app->cmd_in_dir('app', $bead, "exec", "perl", "-MBead::Test::Ba", "-e", 'print $Bead::Test::Ba::VERSION');
is $app->stdout, "1";

# an encoded slash names no file
$dir->child('common/cpanfile')->spew("requires 'Bead::Test::Fu', url => 'file:patches%2Fmy%20dists/Bead-Test-Fu-1.tar.gz';\n");
$app->cmd_in_dir('app', $bead, 'install');
isnt $app->exit_code, 0, "%2F is refused";
like $app->stderr, qr/Bead::Test::Fu: .*%2F/;

done_testing;
