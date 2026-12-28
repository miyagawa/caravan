# caravan: `caravan package` packages every dist cpanfile.snapshot pins, as `install --cached`
# may need any of them: one another OS needs (kept in the snapshot, PER-47) too, which
# this machine's graph doesn't reach. A project on a file: mirror is packaged from the
# mirror's own files (they aren't copied into the download cache); an archive gone from
# it is reported with the mirror it was looked for on. Offline: the darkpan only (no CPAN
# fallback), and a dead proxy for anything that would still go out.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);

$ENV{$_} = "http://127.0.0.1:9" for qw(http_proxy https_proxy HTTP_PROXY HTTPS_PROXY all_proxy ALL_PROXY);
delete @ENV{qw(no_proxy NO_PROXY)};
my $other = $^O eq 'MSWin32' ? 'linux' : 'MSWin32';
my $app = cli(clean => 1);
my $dir = $app->dir;

my $mirror = $dir->child('darkpan');
# the darkpan is the default index: it replaces public CPAN
$ENV{CARAVAN_DEFAULT_INDEX} = "file://$mirror";
my $authors = $mirror->child('authors/id/L/LO/LOCAL');
$authors->mkpath;
my @rows;
for my $name (qw(Caravan-Test-PkgHere Caravan-Test-PkgThere)) {
    (my $module = $name) =~ s/-/::/g;
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    my $tar = Archive::Tar->new;
    $tar->add_data("$name-1/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$module", VERSION => "1");\n});
    $tar->add_data("$name-1/$path", qq{package $module;\nour \$VERSION = "1";\n1;\n});
    $tar->write($authors->child("$name-1.tar.gz")->stringify, COMPRESS_GZIP) or die $tar->error;
    push @rows, [ $module, 1, "L/LO/LOCAL/$name-1.tar.gz" ];
}
my $index = "File: 02packages.details.txt\nLine-Count: " . @rows . "\n\n" . join("", map { sprintf "%-40s %s  %s\n", @$_ } @rows);
$mirror->child('modules')->mkpath;
gzip \$index => $mirror->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;

$app->write_cpanfile("mirror 'file://$mirror';\nrequires 'Caravan::Test::PkgHere';\nrequires 'Caravan::Test::PkgThere';\n");
$app->run_ok("install");
# only $other needs PkgThere now: the snapshot keeps it
$app->write_cpanfile("mirror 'file://$mirror';\nrequires 'Caravan::Test::PkgHere';\nif (\$^O eq '$other') { requires 'Caravan::Test::PkgThere' }\n");
$app->run_ok("install");
like $dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-PkgThere-1$/m, "the snapshot keeps ${other}'s pin";

$app->run_ok("package");
like $app->stdout, qr/^Packaged 2 dists /m, "both packaged" or diag $app->stdout, $app->stderr;
for my $name (qw(Caravan-Test-PkgHere Caravan-Test-PkgThere)) {
    ok -f $dir->child("vendor/cache/authors/id/L/LO/LOCAL/$name-1.tar.gz"), "$name is in vendor/cache";
}
my $packaged = do {
    my $z = IO::Uncompress::Gunzip->new($dir->child('vendor/cache/modules/02packages.details.txt.gz')->stringify) or die;
    local $/; <$z>;
};
like $packaged, qr/^Caravan::Test::PkgThere\s+1\s+L\/LO\/LOCAL\/Caravan-Test-PkgThere-1\.tar\.gz$/m, "and in its index";
ok !-e $dir->child('.state/cache/dists'), "read from the file: mirror, not the download cache";

# gone from the mirror: say where it was looked for; caravan install wouldn't bring it back
$dir->child('vendor')->remove_tree;
$authors->child('Caravan-Test-PkgThere-1.tar.gz')->remove;
$app->run("package");
isnt $app->exit_code, 0, "an archive its mirror lacks fails";
like $app->stderr, qr/L\/LO\/LOCAL\/Caravan-Test-PkgThere-1\.tar\.gz not found in .*, nor on its mirror \(file:\/\/\Q$mirror\E\/?\)$/m, "naming its mirror" or diag $app->stderr;
unlike $app->stderr, qr/Run `caravan install`/, "not a hint that doesn't help";

done_testing;

use IO::Uncompress::Gunzip ();
