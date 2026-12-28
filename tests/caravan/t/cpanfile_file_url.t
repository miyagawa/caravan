# caravan: file: urls in a cpanfile are read from the directory of the cpanfile's real path, and
# %-decoded as URI::file decodes them (PER-178)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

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
dist('Caravan-Test-Fu', 'Caravan::Test::Fu', '1');
dist('Caravan-Test-Ba', 'Caravan::Test::Ba', '1');

# app/cpanfile is a link to common/cpanfile: file:patches/... is common/patches/...
$dir->child('common/cpanfile')->spew("requires 'Caravan::Test::Fu', url => 'file:patches/my%20dists/Caravan-Test-Fu-1.tar.gz';\n");
$dir->child('app')->mkpath;
symlink "../common/cpanfile", $dir->child('app/cpanfile') or die $!;

$app->run_in_dir('app', 'install');
is $app->exit_code, 0, "installs from the url next to the real cpanfile, %20 decoded" or diag $app->stderr;
$app->run_in_dir('app', "exec", "perl", "-MCaravan::Test::Fu", "-e", 'print $Caravan::Test::Fu::VERSION');
is $app->stdout, "1";

# caravan add writes the url relative to the real cpanfile, %-encoded
$app->run_in_dir('app', 'add', "Caravan::Test::Ba\@../common/patches/my dists/Caravan-Test-Ba-1.tar.gz");
is $app->exit_code, 0, "caravan add a path with a space" or diag $app->stderr;
ok -l $dir->child('app/cpanfile'), "the cpanfile is still a link";
like $dir->child('common/cpanfile')->slurp, qr{^requires 'Caravan::Test::Ba', url => 'file:patches/my%20dists/Caravan-Test-Ba-1\.tar\.gz';$}m;
$app->run_in_dir('app', "exec", "perl", "-MCaravan::Test::Ba", "-e", 'print $Caravan::Test::Ba::VERSION');
is $app->stdout, "1";

# an encoded slash names no file
$dir->child('common/cpanfile')->spew("requires 'Caravan::Test::Fu', url => 'file:patches%2Fmy%20dists/Caravan-Test-Fu-1.tar.gz';\n");
$app->run_in_dir('app', 'install');
isnt $app->exit_code, 0, "%2F is refused";
like $app->stderr, qr/Caravan::Test::Fu: .*%2F/;

done_testing;
