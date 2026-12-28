# caravan: META provides with `"version": null` is a package with no version, as CPAN::Meta
# reads it (undef), not version 0: the snapshot says `undef`, as Carton writes it.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);
use Path::Tiny ();


my $mirror = Path::Tiny->tempdir;
my $authors = $mirror->child('authors/id/N/NU/NULL');
$authors->mkpath;

my $tar = Archive::Tar->new;
$tar->add_data("Caravan-Test-NullVer-1/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::NullVer", VERSION => "1");\n});
$tar->add_data("Caravan-Test-NullVer-1/lib/Caravan/Test/NullVer.pm", qq{package Caravan::Test::NullVer;\nour \$VERSION = "1";\npackage Caravan::Test::NullVer::Inner;\n1;\n});
$tar->add_data("Caravan-Test-NullVer-1/META.json", <<'JSON');
{
   "name" : "Caravan-Test-NullVer",
   "version" : "1",
   "abstract" : "a package with a null version",
   "author" : [ "nobody" ],
   "license" : [ "perl_5" ],
   "dynamic_config" : 0,
   "meta-spec" : { "version" : 2 },
   "release_status" : "stable",
   "provides" : {
      "Caravan::Test::NullVer" : { "file" : "lib/Caravan/Test/NullVer.pm", "version" : "1" },
      "Caravan::Test::NullVer::Inner" : { "file" : "lib/Caravan/Test/NullVer.pm", "version" : null }
   }
}
JSON
$tar->write($authors->child("Caravan-Test-NullVer-1.tar.gz")->stringify, COMPRESS_GZIP) or die $tar->error;

$mirror->child('modules')->mkpath;
my $rows = sprintf "%-40s %s  %s\n", 'Caravan::Test::NullVer', 1, 'N/NU/NULL/Caravan-Test-NullVer-1.tar.gz';
$rows .= sprintf "%-40s %s  %s\n", 'Caravan::Test::NullVer::Inner', 'undef', 'N/NU/NULL/Caravan-Test-NullVer-1.tar.gz';
my $text = "File: 02packages.details.txt\nLine-Count: 2\n\n$rows";
gzip \$text => $mirror->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;

my $app = cli(clean => 1);
$app->write_cpanfile("mirror 'file://$mirror';\nrequires 'Caravan::Test::NullVer';\n");
$app->run_ok("install");
my $snap = $app->dir->child('cpanfile.snapshot')->slurp;
like $snap, qr{^      Caravan::Test::NullVer::Inner undef$}m, "a null provides version is undef in the snapshot" or diag $snap;
like $snap, qr{^      Caravan::Test::NullVer 1$}m, "the versioned package keeps its version";

done_testing;
